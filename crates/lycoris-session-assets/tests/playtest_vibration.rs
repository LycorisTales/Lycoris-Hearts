//! Actual USA Direct83 bytes plus bounded task9/wait8 and checkpoint futures.
//! This isolates an authored command; it does not invent a historical caller,
//! run the entire event202, or claim production LycoState codec coverage.
use lycoris_core::{GameBuild, sha256::Sha256};
use lycoris_engine::{
    character_files::{CharacterFileKey, CharacterFiles, Completion},
    checkpoint::WorldState,
    commands::{
        DecodedCommand,
        request::{EngineRequest, RequestOrigin, VibrationCommand},
    },
    interpreter::ScriptHost,
    vibration::{MotorPair, MotorWrite, VibDescriptor, VibState, VibrationRuntime},
    wait::TriggerRecord,
    world::{EventAssets, PlaybackPolicy, World, WorldHost, vibration::PreparedVibMember},
};
use lycoris_formats::{evd::Script, kods::Kods};
use lycoris_session_assets::SourceAssets;
use std::{io, path::PathBuf, sync::Arc};

const PULSE_SHA256: &str = "57632653c3b00dbc591eaabe60f68d19884d92d148bf570d053487ba064879d4";
const PULSE_OFFSET: usize = 0x148;
const LAST_BOUNDARY: u64 = 15;

fn source_path() -> io::Result<PathBuf> {
    std::env::var_os("LYCORIS_USA_ISO")
        .or_else(|| std::env::var_os("LYCORIS_GAME_PATH"))
        .map(PathBuf::from)
        .ok_or_else(|| io::Error::other("original USA source required"))
}

fn prepared_pulse(path: &std::path::Path) -> io::Result<(SourceAssets, Arc<[u8]>, DecodedCommand)> {
    let (mut assets, build, _) = SourceAssets::open(path)?;
    assert_eq!(build, GameBuild::Usa);
    assets.prepare_map_for_script(754, || false)?;
    let payload = assets
        .map_script(754, 202)?
        .ok_or_else(|| io::Error::other("USA960/2~0/202 is absent"))?;
    assert_eq!(payload.len(), 1080);
    assert_eq!(Sha256::digest_hex(&payload), PULSE_SHA256);
    assert_eq!(
        &payload[PULSE_OFFSET..PULSE_OFFSET + 8],
        &[0x83, 1, 0, 0x80, 0xc8, 0, 0x0a, 0]
    );
    let script = Script::parse(&payload, 1 << 20, 65_536)?;
    let command = DecodedCommand::from_instruction(&script.instruction(PULSE_OFFSET)?)?;
    assert_eq!(command.header, 0x8000_0183);
    assert_eq!(command.opcode, 0x83);
    assert_eq!(command.argument, 0);
    assert_eq!(command.operands, [0x000a_00c8]);
    assert!(matches!(
        assets.prepared_map_vibration(754)?,
        Some(PreparedVibMember::Absent)
    ));
    Ok((assets, payload, command))
}

fn pulse_world(assets: &mut SourceAssets, command: DecodedCommand) -> io::Result<World> {
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    // This test enables only the logical native pad option. There is no device.
    world.vibration.set_option(true);
    world.map.displayed = Some(754);
    WorldHost {
        world: &mut world,
        assets,
    }
    .request(EngineRequest::Vibration(VibrationCommand {
        origin: RequestOrigin {
            tick: 0,
            slot: 0,
            mode: 3,
            script: 202,
        },
        command,
    }))?;
    assert_eq!(world.vibration.player.direct_words, [200, 0x800a_0000, 0]);
    assert_eq!(world.vibration.player.descriptor, VibDescriptor::default());
    assert!(world.vibration.player.attachment.is_none());
    Ok(world)
}

fn wait8(world: &mut World, assets: &mut SourceAssets) -> bool {
    // An explicit inspection probe, not an asserted authored event202 wait.
    WorldHost { world, assets }
        .check_trigger(TriggerRecord {
            loading: Default::default(),
            kind: 8,
            argument: 0,
            flags: 0,
            payload: 0,
        })
        .expect("native type8 is owned")
}

fn digest(world: &World) -> String {
    world.seeded_digest("usa-map754-direct83-task9-v1".into())
}

#[derive(Debug, PartialEq)]
struct PulseBoundary {
    tick: u64,
    before_task9: bool,
    after_task9: bool,
    writes: Vec<MotorWrite>,
    vibration: VibrationRuntime,
    digest: String,
}

fn pulse_boundary(
    world: &mut World,
    assets: &mut SourceAssets,
    tick: u64,
) -> io::Result<PulseBoundary> {
    world.set_tick(tick);
    let before_task9 = wait8(world, assets);
    let mut ordered = world.vibration.clone();
    let writes = ordered.run(1.0)?;
    world.run_vibration(1.0, tick)?;
    assert_eq!(world.vibration, ordered);
    let after_task9 = wait8(world, assets);
    assert_eq!(before_task9, tick <= 11, "script-side boundary {tick}");
    assert_eq!(after_task9, tick <= 10, "task9 boundary {tick}");
    let active = MotorPair {
        small: false,
        large: 200,
    };
    let zero = MotorPair::default();
    assert_eq!(
        world.vibration.requested_pair(),
        if tick <= 10 { active } else { zero }
    );
    assert_eq!(
        world.vibration.player.state,
        if tick <= 10 {
            VibState::Playing
        } else {
            VibState::Stopped
        }
    );
    let expected_writes = match tick {
        1 => vec![MotorWrite {
            port: 0,
            pair: active,
        }],
        11 => vec![
            MotorWrite {
                port: 0,
                pair: zero
            };
            2
        ],
        _ => vec![],
    };
    assert_eq!(writes, expected_writes);
    assert_eq!(
        world.vibration.player.clock.to_bits(),
        (tick.min(10) as f32).to_bits()
    );
    Ok(PulseBoundary {
        tick,
        before_task9,
        after_task9,
        writes,
        vibration: world.vibration.clone(),
        digest: digest(world),
    })
}

#[test]
#[ignore = "requires original USA source through LYCORIS_USA_ISO or LYCORIS_GAME_PATH"]
fn usa_map754_direct83_task9_and_wait8_checkpoint_future() -> io::Result<()> {
    let path = source_path()?;
    let (mut assets, payload, command) = prepared_pulse(&path)?;
    let mut world = pulse_world(&mut assets, command)?;
    let mut cuts = vec![(0, WorldState::capture(&world), digest(&world))];
    let mut expected = Vec::new();
    for tick in 1..=LAST_BOUNDARY {
        expected.push(pulse_boundary(&mut world, &mut assets, tick)?);
        if tick == 6 {
            cuts.push((tick, WorldState::capture(&world), digest(&world)));
        }
    }
    assert!(world.diagnostics().is_empty());
    for (cut_tick, cut, cut_digest) in cuts {
        let mut restored = World::new(GameBuild::Usa, PlaybackPolicy::default());
        cut.restore(&mut restored)?;
        restored.set_tick(cut_tick);
        assert_eq!(digest(&restored), cut_digest);
        for tick in cut_tick + 1..=LAST_BOUNDARY {
            assert_eq!(
                pulse_boundary(&mut restored, &mut assets, tick)?,
                expected[tick as usize - 1]
            );
        }
    }

    // A fresh provider re-reads the actual authored bytes. Neither cached
    // source identity nor a historical executable override supplies this run.
    let (mut fresh_assets, fresh_payload, fresh_command) = prepared_pulse(&path)?;
    assert_eq!(payload.as_ref(), fresh_payload.as_ref());
    let mut cold = pulse_world(&mut fresh_assets, fresh_command)?;
    for tick in 1..=LAST_BOUNDARY {
        assert_eq!(
            pulse_boundary(&mut cold, &mut fresh_assets, tick)?,
            expected[tick as usize - 1]
        );
    }
    assert!(cold.diagnostics().is_empty());
    Ok(())
}

const ACTION_LISTS: &[(u16, &[u16])] = &[
    (1, &[20]),
    (96, &[1, 2, 3, 19, 20]),
    (265, &[1, 2, 3, 4]),
    (1063, &[1, 2, 3, 4, 5, 6, 7, 20]),
    (
        1064,
        &[
            1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16, 17, 18, 20, 30, 31, 32, 33, 34,
            35, 36, 37, 38, 39, 40, 41, 42, 43, 44, 45, 46, 50,
        ],
    ),
    (2062, &[]),
    (2126, &[1, 2]),
    (4013, &[]),
];

#[test]
#[ignore = "requires original USA source through LYCORIS_USA_ISO or LYCORIS_GAME_PATH"]
fn usa_original_detach_characters_have_no_action_vib_member3() -> io::Result<()> {
    let (mut assets, build, _) = SourceAssets::open(&source_path()?)?;
    assert_eq!(build, GameBuild::Usa);
    // Native character-file metadata is prepared before any Run-side span
    // lookup; opening the source alone intentionally leaves that index absent.
    assets.prepare_script_resource_metadata()?;
    let mut hash = Sha256::new();
    hash.update(b"playtest-vibration-action-sources-v1\0");
    let mut packed_total = 0u64;
    let mut file_count = 0;
    for &(character, expected_lists) in ACTION_LISTS {
        let mut actual_lists = Vec::new();
        // The source inventory pins all nonempty rows in this bounded native
        // list range. Variant100 is not silently interpreted as action list100.
        for list in 0..=255u16 {
            let Some(span) = assets.character_file_span(character, 7, list)? else {
                continue;
            };
            actual_lists.push(list);
            assert!(span.length <= 4 << 20);
            packed_total += span.length;
            assert!(packed_total <= 64 << 20);
            let raw = assets
                .prepare_character_file(span)?
                .ok_or_else(|| io::Error::other("inventoried action source disappeared"))?;
            assert_eq!(raw.len() as u64, span.length);
            let key = CharacterFileKey::action(character, list);
            let mut files = CharacterFiles::default();
            let incarnation = files
                .load(key, Some(span), None)
                .incarnation()
                .ok_or_else(|| io::Error::other("actual action span refused"))?;
            assert_eq!(
                files.complete(key, incarnation, Arc::clone(&raw))?,
                Completion::Installed
            );
            let decoded = files
                .ready_file(key, incarnation)
                .ok_or_else(|| io::Error::other("actual action source did not develop"))?;
            assert!(decoded.len() <= 8 << 20);
            let archive = Kods::parse(&decoded, 0)?;
            assert!(
                archive.count <= 3 || archive.internal_address(3)?.is_none(),
                "positive81 source unexpectedly exists for {character}/list{list}"
            );
            assert!(files.ready_member(key, incarnation, 3).is_none());
            hash.update(&character.to_le_bytes());
            hash.update(&list.to_le_bytes());
            hash.update(&span.disk.to_le_bytes());
            hash.update(&span.offset.to_le_bytes());
            hash.update(&span.length.to_le_bytes());
            let mut body = Sha256::new();
            body.update(&raw);
            hash.update(&body.finish());
            let mut body = Sha256::new();
            body.update(&decoded);
            hash.update(&body.finish());
            file_count += 1;
        }
        assert_eq!(
            actual_lists, expected_lists,
            "USA character{character}/kind7 inventory"
        );
    }
    assert_eq!(file_count, 57);
    assert_eq!(packed_total, 280_576);
    assert_eq!(
        hash.finish_hex(),
        "f7140c7e7d8230f7b47fd6bb55a8d5e2f44bfee67325c1bdb93238f26ccf51c8"
    );
    Ok(())
}
