//! USA source-qualified Move/Option admission and private A0 companions.
//! Controlled pose/section setup is explicit. These fixtures do not identify
//! the unnamed tick13898/map8 historical caller or reproduce a whole scene.
use lycoris_core::{DiskIndex, GameBuild, sha256::Sha256};
use lycoris_engine::{
    actor_session::ActorSession,
    actors::ActorId,
    animation_driver::ClipAddress,
    checkpoint::WorldState,
    commands::{
        DecodedCommand,
        actor_requests::FallControl,
        request::{ActorCommand, EngineRequest, RequestOrigin},
    },
    fall_control::{DEFINED_JUMP_SPEED, DEFINED_JUMP_TERM},
    flags::EventFlags,
    interpreter::Interpreter,
    placement::Vector3,
    rng::EngineRandom,
    world::{EventAssets, PlaybackPolicy, World},
};
use lycoris_formats::{evd::Script, kods::Kods};
use lycoris_session_assets::SourceAssets;
use std::{io, path::PathBuf, sync::Arc};

const FIELD_SET: u32 = 0x401;
const ACTIVE_SLOT: u8 = 3;

fn source_path() -> io::Result<PathBuf> {
    std::env::var_os("LYCORIS_GAME_PATH")
        .map(PathBuf::from)
        .ok_or_else(|| io::Error::other("LYCORIS_GAME_PATH required"))
}

fn source() -> io::Result<SourceAssets> {
    let (mut assets, build, _) = SourceAssets::open(&source_path()?)?;
    assert_eq!(build, GameBuild::Usa);
    assets.prepare_script_resource_metadata()?;
    Ok(assets)
}

fn companion(
    assets: &mut SourceAssets,
    disk: u32,
    index: u32,
    expected_hash: &str,
    mode: u8,
    frame: u32,
) -> io::Result<Arc<[u8]>> {
    let address = ClipAddress {
        disk: DiskIndex(disk),
        set: FIELD_SET,
        index,
        slot: ACTIVE_SLOT,
    };
    let payload = assets
        .animation_script(address)?
        .ok_or_else(|| io::Error::other(format!("{address} companion absent")))?;
    // GetKodsAddress supplies a pointer without a length. The production VFS
    // retains its enclosing suffix; the reference browser's next-offset span
    // is a separate tool boundary, including any archive padding. Qualify
    // both without truncating the payload the private owner will execute.
    let (offset, member_bytes, evd_bytes, evd_hash, pointer_hash) = match (disk, index) {
        (1207, 7) => (
            120208,
            80,
            68,
            "b1c4a9248b920f1ddc26de78a1a78e60990804869f5fbb546f9bf66efa8ce561",
            "f5204268cac5cb885717093a62af2c3db5c5ad22c61bd2c55c73e34d274d8e6b",
        ),
        (1384, 11) => (
            165792,
            48,
            48,
            "77ee703b288c630faea2b2389b25ebbb3b975000b367f6dea2ba89ce472a80de",
            "4aadaa2c6e37f4b2e4c629d0428c0c2927714213039104ebafa7b0a1c337b69e",
        ),
        (1384, 161) => (
            561856,
            1344,
            52,
            "2290e6890874b4ddb437352a911be27f23380282d9d82040fe5a8ce77e4c77bc",
            "b4a6bcb759b4fe365765099babdfe13a0ca22d4f797eaa146c7463cff5305a6f",
        ),
        (1621, 11) => (
            6400,
            48,
            48,
            "361acf632c6820957c160497a4f871ecf80142caf6fb485dfe0579420065c34e",
            "5c8e811ed6e5f8599b1abfa3c71fecf91caf7d7d668cefafc4812366c5f2970c",
        ),
        (1621, 161) => (
            12832,
            1504,
            52,
            "a51470e5d610a20fac1a9b395f114bd82dd929dd1e81abad9ff613daeca326f5",
            "738fadc92c923c56ef7df681222076a52d52aff8a22302f6f141963e8e5bc6a6",
        ),
        _ => return Err(io::Error::other("unqualified source companion")),
    };
    let set = assets
        .animation_set_source(DiskIndex(disk), FIELD_SET)?
        .ok_or_else(|| io::Error::other("companion enclosing set absent"))?;
    let member = Kods::parse(&set, 0)?
        .internal_slices()?
        .into_iter()
        .find(|slice| slice.slot == (address.member() + 1) as usize)
        .ok_or_else(|| io::Error::other("companion table row absent"))?;
    assert_eq!((member.offset, member.bytes), (offset, member_bytes));
    let bounded = &set[member.offset..member.offset + member.bytes];
    assert_eq!(Sha256::digest_hex(bounded), expected_hash);
    assert!(
        payload.as_ref() == &set[member.offset..],
        "retained provider payload must be the exact native pointer suffix"
    );
    assert_eq!(Sha256::digest_hex(&payload), pointer_hash);
    let authored = Script::parse_slice(bounded, bounded.len(), 65_536)?;
    let table_end =
        authored.markers.table_word_offset as usize * 4 + 4 + authored.markers.entries.len() * 4;
    assert_eq!(table_end, evd_bytes);
    assert_eq!(Sha256::digest_hex(&bounded[..table_end]), evd_hash);
    let parsed = Script::parse_slice(&payload, payload.len(), 65_536)?;
    assert_eq!(parsed.markers.entries, authored.markers.entries);
    let marker = parsed.script.instruction(0x0c)?;
    assert_eq!(marker.header, 0xb000_00f0 | (frame << 8));
    let command = DecodedCommand::from_instruction(&parsed.script.instruction(0x10)?)?;
    assert_eq!((command.opcode, command.argument), (0xa0, mode));
    println!(
        "USA {disk}#1.1/{} member_bytes={member_bytes} member_hash={expected_hash} \
        evd_bytes={evd_bytes} evd_hash={evd_hash} pointer_bytes={} pointer_hash={pointer_hash} \
        frame={frame} A0/{mode} operands={:?}",
        index * 2 + 1,
        payload.len(),
        command.operands
    );
    Ok(payload)
}

/// ActorSession executes native Create/Load, settled shared load, AttachData,
/// sorted mask1 construction and RCAD SettingCharacter. WorldState copies that
/// actual boundary; reopening an equivalent provider does not construct rows.
fn installed_actor(
    character: u32,
    direct: Option<(u32, f32)>,
) -> io::Result<(World, SourceAssets, ActorId)> {
    let assets = source()?;
    let mut viewer = ActorSession::new(GameBuild::Usa, Box::new(assets));
    let id = viewer.install(character, 0, 1)?;
    viewer.load_animation_set(ACTIVE_SLOT, FIELD_SET)?;
    if let Some((index, frame)) = direct {
        viewer.switch_direct(ACTIVE_SLOT, index, 0, 0, frame, 0.0, 1.0, 0.0)?;
    }
    let actor = viewer.world().actors.get(id).unwrap();
    assert!(actor.data_attached && actor.fall.is_some() && actor.collision_present);
    assert!(actor.option_qualified);
    assert_eq!(actor.option_present, actor.attributes.unwrap().option_class);
    assert!(
        actor.render.differential_motion,
        "qualified SettingCharacter forces +08 bit17"
    );
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    WorldState::capture(viewer.world()).restore(&mut world)?;
    // The native private SCR_DATA must supply its actual actor, not this stale
    // unrelated global default. No scene or background is installed.
    world.slot_defaults = (777, 4);
    assert_eq!(world.map.slots.slots()[0].status & 0x40, 0);
    Ok((world, source()?, id))
}

fn interpreter(battle: bool) -> Interpreter {
    let mut flags = EventFlags::from_words([0; 256]);
    flags.set(220, battle);
    Interpreter::new(flags, EngineRandom::from_seed(17))
}

fn run(
    world: &mut World,
    assets: &mut SourceAssets,
    scripts: &mut Interpreter,
    tick: u64,
) -> io::Result<()> {
    world.set_tick(tick);
    world.run_actors_with_scripts(assets, 1.0, Some(scripts))?;
    assert!(
        scripts.slots().iter().all(|slot| !slot.live()),
        "private companions must not allocate a global event slot"
    );
    Ok(())
}

#[test]
#[ignore = "requires original USA source through LYCORIS_GAME_PATH"]
fn usa_jack_automatic_kind1_queues_real_clip7_and_authored_frame5_start_then_restores()
-> io::Result<()> {
    let (mut world, mut assets, id) = installed_actor(1, None)?;
    let payload = companion(
        &mut assets,
        1207,
        7,
        "918b8743110134dee510de47adc400b5ecf75883783d918ff906a8cbd2d199b6",
        1,
        5,
    )?;
    let parsed = Script::parse_slice(&payload, payload.len(), 65_536)?;
    let authored = DecodedCommand::from_instruction(&parsed.script.instruction(0x10)?)?;
    assert_eq!(
        authored.operands,
        [5.0f32, 15.0, 50.0, -1.0, -1.0].map(f32::to_bits)
    );
    let set = assets
        .animation_set_source(DiskIndex(1207), FIELD_SET)?
        .ok_or_else(|| io::Error::other("Jack retained field source absent"))?;
    assert!(
        Kods::parse(&set, 0)?.internal_address(14)?.is_some(),
        "actual CMotionAtrb clip7 capability is member14, not an HFAS flag"
    );
    // USA2BB738..740 skips SetMSActiveSlotByType when GetEzMotion returns
    // motion0. Ordinary Ez0 therefore retains InitParam's active slot0; the
    // install has already loaded the actual field set there. The duplicate
    // field set in slot3 does not become active merely because it was loaded.
    // No fake source/capability or direct clip7 is injected.
    world.execute(
        &mut assets,
        EngineRequest::Actor(ActorCommand {
            origin: RequestOrigin {
                tick: 0,
                slot: 0,
                mode: 1,
                script: 0,
            },
            command: DecodedCommand {
                offset: 0,
                header: 0,
                opcode: 0x23,
                argument: 1,
                operand_count: 3,
                keep_going: false,
                operands: vec![1, 0, 0],
            },
        }),
    )?;
    let actor = world.actors.get_mut(id).unwrap();
    assert!(actor.option_present, "actual Jack RCAD enables Option");
    assert_eq!(actor.animation.motion_active_slot, 0);
    assert_eq!(actor.animation_slot(0), Some(FIELD_SET));
    assert!(actor.anim.running().is_none());
    // Controlled drop origin: native follow-disabled height=-handler.Y.
    actor.set_local_position(Vector3::new(0.0, -150.0, 0.0));
    actor.floor.landscape_follow = false;
    let mut scripts = interpreter(false);
    run(&mut world, &mut assets, &mut scripts, 1)?;
    let actor = world.actors.get(id).unwrap();
    let (priority, request) = actor
        .animation
        .field_immediate
        .expect("actual Option must queue its immediate motion group");
    assert_eq!(priority, 8);
    assert_eq!(
        (
            request.resolution.slot,
            request.resolution.motion,
            request.resolution.group
        ),
        (0, 3, 0)
    );
    assert_eq!(request.request.flags, 0x16);
    assert_eq!(
        actor.fall.as_ref().unwrap().inertia.to_f32(),
        [0.0, -7.0, 5.0, 1.0]
    );
    assert_eq!(actor.fall.as_ref().unwrap().flags & 8, 8);
    assert_eq!(actor.floor.climb_limit, 0.0);
    let queued = WorldState::capture(&world);
    let queued_slots = scripts.slots_snapshot();
    let mut traces = Vec::new();
    for replay in 0..2 {
        if replay != 0 {
            queued.restore(&mut world)?;
            scripts.restore_slots(queued_slots.clone())?;
        }
        let mut trace = Vec::new();
        let mut reached_at = None;
        for tick in 2..=48 {
            run(&mut world, &mut assets, &mut scripts, tick)?;
            let actor = world.actors.get(id).unwrap();
            let fall = actor.fall.as_ref().unwrap();
            if reached_at.is_none() && fall.durations() == [10.0, 35.0, -1.0, -1.0] {
                reached_at = Some(tick);
                assert_eq!(actor.animation.clip.unwrap().index, 7);
                assert_eq!(actor.animation.clip.unwrap().slot, 0);
                assert_eq!(fall.flags & 8, 0, "authored A0/1 consumes the armed vector");
                assert!((2..=6).contains(&fall.section));
            }
            trace.push((
                world.seeded_digest("actual Jack private Fall".into()),
                actor.animation.clip,
                actor.anim.counter().to_bits(),
                fall.clone(),
            ));
            if reached_at.is_some_and(|start| tick >= start + 8) {
                break;
            }
        }
        assert!(
            reached_at.is_some(),
            "real automatic source must reach clip7 frame5 A0/1"
        );
        traces.push(trace);
    }
    assert_eq!(
        traces[0], traces[1],
        "queued row, private cursor and every Fall future replay"
    );
    println!(
        "USA Jack automatic source: {} exact restored Run boundaries",
        traces[0].len()
    );
    Ok(())
}

#[test]
#[ignore = "requires original USA source through LYCORIS_GAME_PATH"]
fn usa_actual_land_and_jump_private_markers_retain_native_order_and_checkpoint_future()
-> io::Result<()> {
    for (character, disk, land_frame, jump_frame, speed, land_hash, jump_hash) in [
        (
            178,
            1384,
            20,
            15,
            15.0,
            "77ee703b288c630faea2b2389b25ebbb3b975000b367f6dea2ba89ce472a80de",
            "b4a6bcb759b4fe365765099babdfe13a0ca22d4f797eaa146c7463cff5305a6f",
        ),
        (
            1110,
            1621,
            0,
            0,
            5.0,
            "361acf632c6820957c160497a4f871ecf80142caf6fb485dfe0579420065c34e",
            "738fadc92c923c56ef7df681222076a52d52aff8a22302f6f141963e8e5bc6a6",
        ),
    ] {
        for (index, frame, mode, hash) in [
            (11, land_frame, 4, land_hash),
            (161, jump_frame, 5, jump_hash),
        ] {
            let (mut world, mut assets, id) =
                installed_actor(character, Some((index, frame as f32)))?;
            companion(&mut assets, disk, index, hash, mode, frame)?;
            world.actors.get_mut(id).unwrap().floor.landscape_follow = false;
            if mode == 5 {
                // Controlled admitted section, through the actual grouped owner.
                world.apply_fall_control_with_battle_flag(
                    &mut assets,
                    id,
                    FallControl::Land,
                    Some(false),
                )?;
                assert_eq!(
                    world.actors.get(id).unwrap().fall.as_ref().unwrap().section,
                    10
                );
            }
            let before = WorldState::capture(&world);
            let mut scripts = interpreter(false);
            let slots = scripts.slots_snapshot();
            let mut traces = Vec::new();
            for replay in 0..2 {
                if replay != 0 {
                    before.restore(&mut world)?;
                    scripts.restore_slots(slots.clone())?;
                }
                let mut trace = Vec::new();
                for tick in 1..=3 {
                    run(&mut world, &mut assets, &mut scripts, tick)?;
                    let actor = world.actors.get(id).unwrap();
                    let fall = actor.fall.as_ref().unwrap();
                    if tick == 1 {
                        if mode == 4 {
                            assert_eq!(
                                actor.floor.attribute & 2,
                                0,
                                "A0/4 clears actual Collision before changing the Move section"
                            );
                            assert_eq!(
                                fall.section, 11,
                                "Land Change10 precedes the same Run's follow-disabled Option Change11"
                            );
                            assert_eq!(actor.fall_flags_0c() & 0x21, 0x20);
                        } else {
                            assert_eq!(fall.jump_speed(), speed);
                            assert_eq!(
                                fall.definition_mask & (DEFINED_JUMP_SPEED | DEFINED_JUMP_TERM),
                                DEFINED_JUMP_SPEED | DEFINED_JUMP_TERM
                            );
                            assert_eq!(
                                fall.section, 0,
                                "zero-distance native JumpDown is cleared by the later Option tail"
                            );
                            assert_eq!(actor.floor.attribute & 2, 2);
                        }
                    }
                    trace.push((
                        world.seeded_digest("actual private A0".into()),
                        fall.clone(),
                        actor.animation.motion_speed,
                        actor.floor.attribute,
                        actor.anim.counter().to_bits(),
                    ));
                }
                traces.push(trace);
            }
            assert_eq!(traces[0], traces[1]);
        }
    }
    Ok(())
}

#[test]
#[ignore = "requires original USA source through LYCORIS_GAME_PATH"]
fn usa_private_battle_flag220_refuses_only_the_reached_native_tail_without_partial_fall()
-> io::Result<()> {
    for (index, frame, hash, mode) in [
        (
            11,
            20.0,
            "77ee703b288c630faea2b2389b25ebbb3b975000b367f6dea2ba89ce472a80de",
            4,
        ),
        (
            161,
            15.0,
            "b4a6bcb759b4fe365765099babdfe13a0ca22d4f797eaa146c7463cff5305a6f",
            5,
        ),
    ] {
        let (mut world, mut assets, id) = installed_actor(178, Some((index, frame)))?;
        companion(&mut assets, 1384, index, hash, mode, frame as u32)?;
        if mode == 5 {
            // Section0 returns before reading true flag220, even though a
            // private companion is present and the body has an authored speed.
            run(&mut world, &mut assets, &mut interpreter(true), 1)?;
            assert_eq!(
                world
                    .actors
                    .get(id)
                    .unwrap()
                    .fall
                    .as_ref()
                    .unwrap()
                    .jump_speed(),
                0.0
            );
            let (fresh_world, fresh_assets, fresh_id) = installed_actor(178, Some((index, frame)))?;
            assert_eq!(fresh_id, id);
            world = fresh_world;
            assets = fresh_assets;
            world.apply_fall_control_with_battle_flag(
                &mut assets,
                id,
                FallControl::Land,
                Some(false),
            )?;
        }
        let fall = world.actors.get(id).unwrap().fall.clone();
        let attribute = world.actors.get(id).unwrap().floor.attribute;
        let error = run(&mut world, &mut assets, &mut interpreter(true), 1).unwrap_err();
        let fault = error
            .get_ref()
            .and_then(|inner| inner.downcast_ref::<lycoris_engine::accuracy::UnsupportedBehavior>())
            .unwrap();
        assert_eq!(fault.finding, "AM02");
        assert_eq!(fault.opcode, Some(0xa0));
        assert_eq!(fault.offset, Some(0x10));
        assert!(fault.form.contains("plugin"));
        assert_eq!(world.actors.get(id).unwrap().fall, fall);
        assert_eq!(
            world.actors.get(id).unwrap().floor.attribute,
            attribute,
            "unowned admitted plugin tail cannot commit the preceding staged collision clear"
        );
    }
    Ok(())
}

#[test]
#[ignore = "requires original USA source through LYCORIS_GAME_PATH"]
fn usa_two_actual_fall_actors_run_collision_between_private_move_options_and_restore()
-> io::Result<()> {
    let mut viewer = ActorSession::new(GameBuild::Usa, Box::new(source()?));
    let first = viewer.install(1, 0, 1)?;
    viewer.load_animation_set(ACTIVE_SLOT, FIELD_SET)?;
    let second = viewer.install(1, 1, 1)?;
    viewer.load_animation_set(ACTIVE_SLOT, FIELD_SET)?;
    assert!(first.index < second.index);
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    WorldState::capture(viewer.world()).restore(&mut world)?;
    world.slot_defaults = (777, 4);
    let mut assets = source()?;
    companion(
        &mut assets,
        1207,
        7,
        "918b8743110134dee510de47adc400b5ecf75883783d918ff906a8cbd2d199b6",
        1,
        5,
    )?;
    for (id, variant, x) in [(first, 0u32, 0.0), (second, 1u32, 100.0)] {
        world.execute(
            &mut assets,
            EngineRequest::Actor(ActorCommand {
                origin: RequestOrigin {
                    tick: 0,
                    slot: 0,
                    mode: 1,
                    script: 0,
                },
                command: DecodedCommand {
                    offset: 0,
                    header: 0,
                    opcode: 0x23,
                    argument: 1,
                    operand_count: 3,
                    keep_going: false,
                    operands: vec![1 | (variant << 16), 0, 0],
                },
            }),
        )?;
        let actor = world.actors.get_mut(id).unwrap();
        assert!(actor.data_attached && actor.collision_present && actor.option_present);
        assert!(
            actor.floor.attribute & 2 != 0,
            "actual RCAD qualifies the previous Collision owner"
        );
        actor.set_local_position(Vector3::new(x, -150.0, 0.0));
        actor.floor.landscape_follow = false;
    }
    let mut scripts = interpreter(false);
    run(&mut world, &mut assets, &mut scripts, 1)?;
    for id in [first, second] {
        assert_eq!(
            world
                .actors
                .get(id)
                .unwrap()
                .animation
                .field_immediate
                .unwrap()
                .0,
            8
        );
    }
    let queued = WorldState::capture(&world);
    let slots = scripts.slots_snapshot();
    let mut traces = Vec::new();
    for replay in 0..2 {
        if replay != 0 {
            queued.restore(&mut world)?;
            scripts.restore_slots(slots.clone())?;
        }
        let mut trace = Vec::new();
        let mut reached = [false; 2];
        for tick in 2..=24 {
            run(&mut world, &mut assets, &mut scripts, tick)?;
            for (index, id) in [first, second].into_iter().enumerate() {
                let actor = world.actors.get(id).unwrap();
                let fall = actor.fall.as_ref().unwrap();
                if !reached[index] && fall.durations() == [10.0, 35.0, -1.0, -1.0] {
                    reached[index] = true;
                    assert_eq!(
                        actor.animation.clip.map(|clip| clip.index),
                        Some(7),
                        "the first authored frame5 A0/1 write belongs to active clip7"
                    );
                    // Durations remain retained after the source retires its
                    // clip; subsequent boundaries must preserve that state.
                }
            }
            trace.push((
                world.seeded_digest("two actual ordinary Fall actors".into()),
                [first, second].map(|id| {
                    let actor = world.actors.get(id).unwrap();
                    (
                        actor.local_position(),
                        actor.anim.counter().to_bits(),
                        actor.fall.clone(),
                    )
                }),
            ));
        }
        assert_eq!(
            reached,
            [true, true],
            "both real private frame5 A0/1 calls must execute"
        );
        traces.push(trace);
    }
    assert_eq!(traces[0], traces[1]);
    println!(
        "USA two actual ordinary Fall actors: {} exact restored Run boundaries",
        traces[0].len()
    );
    Ok(())
}
