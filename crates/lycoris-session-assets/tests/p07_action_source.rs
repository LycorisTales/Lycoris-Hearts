use lycoris_core::GameBuild;
use lycoris_engine::{
    character_files::{CharacterFileKey, Completion, FileStatus},
    checkpoint::WorldState,
    commands::{
        DecodedCommand,
        request::{ActorCommand, EngineRequest, MessageCommand, RequestOrigin},
    },
    interpreter::ScriptHost,
    world::{EventAssets, PlaybackPolicy, World, WorldHost},
};
use lycoris_session_assets::SourceAssets;
use std::{io, path::PathBuf, sync::Arc};

const CHARACTER: u16 = 264;
const VARIANT: u16 = 100;
const ACTION: u16 = 1;
const PACK_FILE: u16 = 1;

fn source_path() -> io::Result<PathBuf> {
    let path = std::env::var_os("LYCORIS_GAME_PATH")
        .map(PathBuf::from)
        .ok_or_else(|| io::Error::other("LYCORIS_GAME_PATH required"))?;
    if path.is_file() || path.is_dir() {
        Ok(path)
    } else {
        Err(io::Error::new(
            io::ErrorKind::NotFound,
            format!(
                "original USA source required for acceptance: {}",
                path.display()
            ),
        ))
    }
}

fn origin() -> RequestOrigin {
    RequestOrigin {
        tick: 0,
        slot: 0,
        mode: 0,
        script: 0,
    }
}

fn actor_command(opcode: u8, argument: u8, operands: Vec<u32>) -> EngineRequest {
    let header = u32::from(opcode) | ((operands.len() as u32) << 8) | (u32::from(argument) << 16);
    EngineRequest::Actor(ActorCommand {
        origin: origin(),
        command: DecodedCommand {
            offset: 0,
            header,
            opcode,
            argument,
            operand_count: operands.len() as u8,
            keep_going: false,
            operands,
        },
    })
}

fn talk_command(packet: u16) -> EngineRequest {
    // Command89 argument 3 = mode 1 with an inline character selector.
    let operands = vec![
        (u32::from(VARIANT) << 16) | u32::from(CHARACTER),
        u32::from(packet),
    ];
    EngineRequest::Message(MessageCommand {
        origin: origin(),
        command: DecodedCommand {
            offset: 0,
            header: 0x0003_0289,
            opcode: 0x89,
            argument: 3,
            operand_count: 2,
            keep_going: false,
            operands,
        },
        resolved_character: None,
    })
}

#[test]
#[ignore = "requires the original USA source; run explicitly with --ignored"]
fn usa_blackjack_action_file_survives_pack_change_restore_and_actor_delete() -> io::Result<()> {
    let (mut assets, build, _) = SourceAssets::open(&source_path()?)?;
    assert_eq!(build, GameBuild::Usa);
    assets.prepare_script_resource_metadata()?;
    let span = assets
        .character_file_span(CHARACTER, 7, ACTION)?
        .ok_or_else(|| io::Error::other("USA character 264 action 1 has no native metadata"))?;
    assert_eq!(span.disk, 1470);
    assert!(span.length > 0);
    println!(
        "USA character {CHARACTER}/{VARIANT} action {ACTION}: disk {} offset {} length {}",
        span.disk, span.offset, span.length
    );

    let mut world = World::new(build, PlaybackPolicy::default());

    world.execute(
        &mut assets,
        actor_command(
            0x20,
            1,
            vec![
                (u32::from(VARIANT) << 16) | u32::from(CHARACTER),
                2,
                u32::from(ACTION),
            ],
        ),
    )?;
    let actor = world
        .actors
        .find(u32::from(CHARACTER), u32::from(VARIANT))
        .ok_or_else(|| io::Error::other("Command20 did not create Blackjack"))?;
    let key = CharacterFileKey::action(CHARACTER, ACTION);
    let incarnation = world
        .character_files
        .incarnation(key)
        .ok_or_else(|| io::Error::other("Command20 did not admit the action file"))?;
    assert_eq!(
        world.character_files.status(key, incarnation),
        FileStatus::Pending
    );
    let request = world
        .character_files
        .pending_file(key, incarnation)
        .ok_or_else(|| io::Error::other("direct action source did not pend"))?;
    assert_eq!(request.source.span(), span);
    let bytes = assets
        .prepare_character_file(span)?
        .ok_or_else(|| io::Error::other("USA action source read returned none"))?;
    assert_eq!(bytes.len() as u64, span.length);
    assert_eq!(
        world.character_files.complete(key, incarnation, bytes)?,
        Completion::Installed
    );
    let rmf = world
        .character_files
        .action_message_member(key, incarnation)
        .ok_or_else(|| io::Error::other("action Kods member 1 RMF missing"))?;
    assert!(rmf.starts_with(b"RMF1"));
    let packet = assets
        .fixed_message_asset_from_bytes(&rmf, 2)?
        .ok_or_else(|| io::Error::other("USA Blackjack RMF packet 2 missing"))?;
    assert!(!packet.packet.is_empty());
    // Populate the old provider decode cache, then prove the consumers below
    // keep using the World node after a pack selection invalidates that cache.
    let provider_packet = assets
        .character_action_message_asset((CHARACTER, VARIANT), ACTION, 2)?
        .ok_or_else(|| io::Error::other("provider source RMF packet 2 missing"))?;
    assert_eq!(&*provider_packet.packet, &*packet.packet);
    assert_eq!(assets.counts().rmf_cached, 1);

    let expected_script = assets
        .person_act_script_for_action(CHARACTER, VARIANT, ACTION, 4, None)?
        .ok_or_else(|| io::Error::other("USA Blackjack action member 4 EVD missing"))?;
    let actual_script = ScriptHost::script_address(
        &mut WorldHost {
            world: &mut world,
            assets: &mut assets,
        },
        0x0d,
        0,
        CHARACTER,
        VARIANT,
    )?
    .ok_or_else(|| io::Error::other("resident GetScriptAddress mode D missed"))?;
    assert_eq!(&*actual_script, &*expected_script);

    let saved = WorldState::capture(&world);
    let saved_rmf = Arc::clone(&rmf);
    let size = assets
        .packing_file_size(PACK_FILE)?
        .ok_or_else(|| io::Error::other("USA packing file 1 size missing"))?;
    let load = world.packing_files.load(0, PACK_FILE, Some(size), true);
    let lycoris_engine::world::packing_files::LoadResult::Started { generation, .. } = load else {
        return Err(io::Error::other("packing row 0 was not selected"));
    };
    let pack = assets
        .prepare_packing_file(PACK_FILE)?
        .ok_or_else(|| io::Error::other("USA packing file 1 absent"))?;
    assert_eq!(
        world.packing_files.complete(0, generation, pack)?,
        lycoris_engine::world::packing_files::Completion::Installed
    );
    assets.set_packing_files(&world.packing_files);
    assert_eq!(
        assets.counts().rmf_cached,
        0,
        "pack change must invalidate the provider's old RMF cache"
    );
    assert!(Arc::ptr_eq(
        &rmf,
        &world
            .character_files
            .action_message_member(key, incarnation)
            .unwrap()
    ));
    let script_after_pack = ScriptHost::script_address(
        &mut WorldHost {
            world: &mut world,
            assets: &mut assets,
        },
        0x0d,
        0,
        CHARACTER,
        VARIANT,
    )?
    .ok_or_else(|| io::Error::other("resident script vanished after packing change"))?;
    assert_eq!(&*script_after_pack, &*expected_script);

    world.execute(&mut assets, talk_command(2))?;
    let attached = world
        .talk_resources
        .ready_bytes(0)
        .ok_or_else(|| io::Error::other("mode-1 talk did not attach resident RMF"))?;
    assert!(
        Arc::ptr_eq(attached, &rmf),
        "talk must use the retained node member"
    );
    assert_eq!(
        assets.counts().rmf_cached,
        0,
        "script and talk consumers must not re-read the invalidated provider RMF"
    );
    saved.restore(&mut world)?;
    assets.set_packing_files(&world.packing_files);
    assert!(Arc::ptr_eq(
        &saved_rmf,
        &world
            .character_files
            .action_message_member(key, incarnation)
            .unwrap()
    ));

    let mut interpreter = lycoris_engine::interpreter::Interpreter::new(
        lycoris_engine::flags::EventFlags::from_words([0; 256]),
        lycoris_engine::rng::EngineRandom::from_seed(1),
    );
    interpreter.context.build = build;
    let slot = interpreter.slot_mut(0).unwrap();
    slot.defaults.status = 1;
    slot.cursor = lycoris_engine::script::Cursor(Some(12));
    slot.payload = Some(
        [
            0x01445645u32,
            0,
            0,
            0x00810221,
            (u32::from(VARIANT) << 16) | u32::from(CHARACTER),
            1,
            0,
        ]
        .into_iter()
        .flat_map(u32::to_le_bytes)
        .collect::<Vec<_>>()
        .into(),
    );
    interpreter.step_process(
        &mut WorldHost {
            world: &mut world,
            assets: &mut assets,
        },
        0,
    )?;
    assert!(world.actors.get(actor).is_none());
    assert!(
        world.character_files.incarnation(key).is_none(),
        "DeleteOneCharacter must release the last actor action reference"
    );
    Ok(())
}
