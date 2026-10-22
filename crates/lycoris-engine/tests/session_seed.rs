use crate::common;

use lycoris_core::{GameBuild, Tick, sha256::Sha256};
use lycoris_engine::{
    checkpoint::CheckpointLimits,
    game_state::{ITEM_PARAMETER_BYTES, ReadySessionSeed, SeedSource, SessionSeed},
    inventory::ItemInfo,
    personal::{PERSONAL_BYTES, PERSONAL_COUNT},
    session::{PlaybackSession, PreparedEvent, SessionOptions},
    world::EventAssets,
};
use std::{io, sync::Arc};

fn parameter_tables() -> (Vec<u8>, Arc<[u8]>) {
    let mut people = vec![0; PERSONAL_COUNT * PERSONAL_BYTES];
    for id in 1..PERSONAL_COUNT {
        people[id * PERSONAL_BYTES + 0x77] = 1;
        people[id * PERSONAL_BYTES + 0x57] = id as u8;
    }
    let mut items = vec![0; ITEM_PARAMETER_BYTES];
    for (item, kind, model) in [
        (81usize, 1u8, 3001u16),
        (282, 1, 3164),
        (338, 2, 1),
        (584, 3, 0),
        (586, 3, 0),
    ] {
        let offset = item * 28;
        items[offset..offset + 2].copy_from_slice(&model.to_le_bytes());
        items[offset + 0x14] = kind << 4;
        items[offset + 0x16] = 8;
        if item == 81 || item == 282 {
            items[offset + 0x18..offset + 0x1a].copy_from_slice(&0x80u16.to_le_bytes());
        }
    }
    (people, Arc::from(items))
}

fn evd(words: &[u32]) -> Arc<[u8]> {
    Arc::from(
        [0x0144_5645u32]
            .into_iter()
            .chain(words.iter().copied())
            .flat_map(u32::to_le_bytes)
            .collect::<Vec<_>>(),
    )
}

fn header(opcode: u8, operands: usize, argument: u8) -> u32 {
    u32::from(opcode) | ((operands as u32) << 8) | (u32::from(argument) << 16)
}

fn command(opcode: u8, argument: u8, operands: &[u32]) -> Vec<u32> {
    let mut words = vec![header(opcode, operands.len(), argument)];
    words.extend_from_slice(operands);
    words
}

fn prepared(words: &[u32]) -> PreparedEvent {
    let mut event = common::prepared_for(evd(words), GameBuild::Debug);
    event.identity.source_revision = "seed-test".to_owned();
    event.entry.file = 1;
    event
}

#[derive(Default)]
struct NoAssets;
impl EventAssets for NoAssets {}

struct ChainAssets {
    second: Arc<[u8]>,
}
impl EventAssets for ChainAssets {
    fn event_script(&mut self, _file: i32, script: u32) -> io::Result<Option<Arc<[u8]>>> {
        Ok((script == 2).then(|| self.second.clone()))
    }
}

fn options() -> SessionOptions {
    common::session_options()
}

fn ready(seed: &SessionSeed) -> io::Result<ReadySessionSeed> {
    seed.ready()
        .cloned()
        .ok_or_else(|| io::Error::other("seed was not ready"))
}

fn seed_digest(seed: &ReadySessionSeed) -> String {
    let mut hasher = Sha256::new();
    seed.fold_digest(&mut hasher);
    hasher.finish_hex()
}

#[test]
fn provenance_content_digest_covers_every_public_field() -> io::Result<()> {
    let (_, items) = parameter_tables();
    let base = ready(&SessionSeed::blank(
        GameBuild::Debug,
        "source-revision".to_owned(),
        items,
    )?)?;
    let base_digest = seed_digest(&base);
    let mut variants = Vec::new();

    let mut changed = base.clone();
    changed.provenance.source = SeedSource::Imported;
    variants.push(seed_digest(&changed));
    let mut changed = base.clone();
    changed.provenance.build = GameBuild::Usa;
    variants.push(seed_digest(&changed));
    let mut changed = base.clone();
    changed.provenance.source_revision.replace_range(0..1, "S");
    variants.push(seed_digest(&changed));
    let mut changed = base.clone();
    changed.provenance.character_parameters_sha256 = Some("character".to_owned());
    variants.push(seed_digest(&changed));
    let mut changed = base.clone();
    changed.provenance.character_parameters_sha256 = Some(String::new());
    variants.push(seed_digest(&changed));
    let mut changed = base.clone();
    changed.provenance.item_parameters_sha256.push('f');
    variants.push(seed_digest(&changed));
    let mut changed = base;
    changed.provenance.imported_save_sha256 = Some(String::new());
    variants.push(seed_digest(&changed));

    assert!(variants.iter().all(|digest| digest != &base_digest));
    for index in 0..variants.len() {
        assert!(
            variants[index + 1..]
                .iter()
                .all(|digest| digest != &variants[index]),
            "each provenance field must retain an independent digest identity"
        );
    }
    Ok(())
}

#[test]
fn fresh_r1_has_the_proved_jack_title_state() -> io::Result<()> {
    let (people, items) = parameter_tables();
    let seed = SessionSeed::fresh_r1(GameBuild::Debug, "seed-test".to_owned(), &people, items)?;
    let ready = seed
        .ready()
        .ok_or_else(|| io::Error::other("fresh seed was not ready"))?;
    assert_eq!(ready.provenance.source, SeedSource::FreshR1);
    assert_eq!(ready.state.people.len(), 305);
    assert_eq!(
        ready
            .state
            .people
            .get(0)
            .ok_or_else(|| io::Error::other("missing person zero"))?
            .to_bytes(),
        [0; PERSONAL_BYTES],
        "AtFirstProcMain 0x003B60D0..0x003B637C copies ids 1..304, not id 0"
    );
    let jack = ready
        .state
        .people
        .get(1)
        .ok_or_else(|| io::Error::other("missing Jack"))?;
    assert_eq!(jack.money(), 100, "character parameter 006");
    assert_eq!(jack.armor_model(), 1);
    assert_eq!(
        jack.inventory
            .entries()
            .map(|entry| (entry.item(), entry.0[2], entry.0[3]))
            .collect::<Vec<_>>(),
        [
            (2, 1, 0),
            (7, 1, 0),
            (823, 2, 0),
            (832, 1, 0),
            (866, 1, 0),
            (867, 1, 0),
            (81, 1, 1),
            (338, 1, 1),
            (584, 1, 1),
            (586, 1, 1),
        ],
        "event 800/2 offsets 0x14..0x8C and SetEquipedItemByIndex 0x002ADC00"
    );
    assert_eq!(ready.state.config.current_character(), 1);
    assert_eq!(ready.state.config.party(), [1, 0, 0, 0, 0]);
    assert_eq!(ready.state.config.world_clock().counters, [8_424_000, 0]);
    assert_eq!(ready.state.config.target_time(), [0, 1, 0]);
    assert_eq!(ready.entry.active_map, Some(754));
    assert_eq!(ready.state.global_values[17], 1);
    let junzaburo = ready
        .state
        .people
        .get(92)
        .ok_or_else(|| io::Error::other("missing Junzaburo"))?;
    assert_eq!(
        junzaburo
            .inventory
            .entries()
            .map(|entry| (entry.item(), entry.0[2], entry.0[3]))
            .collect::<Vec<_>>(),
        [(282, 1, 1)],
        "event 800/2 0x1D78..0x1D88: opcode 0x19 then opcode 0x1A / set equiped item by index"
    );
    assert_eq!(
        ready
            .state
            .people
            .get(304)
            .and_then(|person| person.inventory.second.first())
            .map(ItemInfo::item),
        Some(867),
        "event 800/2's final opcode 0x19 writes value 17"
    );
    assert!(ready.state.flags.get(928));
    assert!(ready.state.flags.get(929));
    assert!(ready.state.flags.get(930));
    assert!(!ready.state.flags.get(931));
    assert!(ready.state.flags.get(150));
    assert!(ready.initializer.unresolved_other_character_branches);
    assert_eq!(ready.initializer.fixed_flag_writes, 76);
    Ok(())
}

#[test]
fn persistent_mutations_and_provenance_survive_checkpoint_seek() -> io::Result<()> {
    let (_, items) = parameter_tables();
    let seed = SessionSeed::blank(GameBuild::Debug, "seed-test".to_owned(), items)?;
    let mut words = vec![0, 0];

    words.extend(command(0x10, 0, &[42 | (1 << 16)]));
    words.extend(command(0x0f, 0, &[]));
    words.extend(command(0x10, 0, &[42]));
    words.extend(command(0, 0, &[]));
    let mut options = options();
    options.checkpoints = CheckpointLimits {
        interval: 1,
        bytes: 16 * 1024 * 1024,
    };
    let mut session =
        PlaybackSession::start_seeded(prepared(&words), Box::new(NoAssets), options, &seed)?;
    let first = session.run()?;
    assert!(
        session
            .persistent_state()
            .is_some_and(|state| state.flags.get(42))
    );
    session.advance(2)?;
    assert!(
        session
            .persistent_state()
            .is_some_and(|state| !state.flags.get(42))
    );
    let report = session.seek(Tick(1), |_| false)?;
    // Replay the destination Run so the restored persistent state also has a
    // real target picture, even when every Run is a checkpoint boundary.
    assert_eq!(report.from, Tick(0));
    assert_eq!(report.replayed, 1);
    assert!(session.history().peek(Tick(1)).is_some());
    assert!(
        session
            .persistent_state()
            .is_some_and(|state| state.flags.get(42))
    );
    assert_eq!(report.digest, first.digest);
    assert_eq!(
        session
            .session_seed()
            .map(|seed| seed.provenance.source_revision.as_str()),
        Some("seed-test")
    );
    Ok(())
}

#[test]
fn command_01_chain_keeps_one_mutable_seed_copy() -> io::Result<()> {
    let (_, items) = parameter_tables();
    let seed = SessionSeed::blank(GameBuild::Debug, "seed-test".to_owned(), items)?;
    let mut first = vec![0, 0];
    first.extend(command(0x10, 0, &[42 | (1 << 16)]));
    first.extend(command(0x01, 1, &[2]));
    let mut second = vec![0, 0];
    second.extend(command(0x10, 0, &[43 | (1 << 16)]));
    second.extend(command(0, 0, &[]));
    let mut session = PlaybackSession::start_seeded(
        prepared(&first),
        Box::new(ChainAssets {
            second: evd(&second),
        }),
        options(),
        &seed,
    )?;
    session.advance(2)?;
    let state = session
        .persistent_state()
        .ok_or_else(|| io::Error::other("running seed absent"))?;
    assert!(state.flags.get(42));
    assert!(state.flags.get(43));
    assert_eq!(
        session
            .session_seed()
            .map(|seed| seed.provenance.source_revision.as_str()),
        Some("seed-test"),
        "opcode 0x01 replaces script state, not persistent game state"
    );
    Ok(())
}

#[test]
fn imported_seed_restores_config_and_all_saved_personal_records() -> io::Result<()> {
    let (_, items) = parameter_tables();
    let mut save = vec![0; lycoris_formats::save::TITLE_SAVE_SIZE];
    let config = 0x80;
    save[config + 0x10 + 4..config + 0x10 + 8].copy_from_slice(&(1u32 << 10).to_le_bytes());
    save[config + 0x410 + 7 * 4..config + 0x410 + 8 * 4]
        .copy_from_slice(&0x1234_5678u32.to_le_bytes());
    // Current field packed at cfg84A; cfg7F8 is a distinct return point.
    save[config + 0x84a..config + 0x84c].copy_from_slice(&(740u16 | (2 << 10)).to_le_bytes());
    save[config + 0x84c..config + 0x850].copy_from_slice(&[0xf4, 0x01, 0x01, 0x00]);
    save[config + 0x7f8..config + 0x7fc].copy_from_slice(&994u32.to_le_bytes());
    save[config + 0x830..config + 0x832].copy_from_slice(&3u16.to_le_bytes());
    save[config + 0x834..config + 0x838].copy_from_slice(&3u32.to_le_bytes());
    save[config + 8..config + 12].copy_from_slice(&123_456i32.to_le_bytes());
    save[config..config + 4].copy_from_slice(&(0x5000_0000u32).to_le_bytes());
    let jack = 0x8f4 + PERSONAL_BYTES;
    save[jack + 0x77] = 9;
    let seed = SessionSeed::imported(GameBuild::Usa, "seed-test".to_owned(), &save, items)?;
    let ready = seed
        .ready()
        .ok_or_else(|| io::Error::other("imported seed was not ready"))?;
    assert_eq!(ready.provenance.source, SeedSource::Imported);
    assert!(ready.state.flags.get(42));
    assert_eq!(ready.state.global_values[7], 0x1234_5678);
    assert_eq!(ready.state.config.current_character(), 3);
    assert_eq!(ready.state.config.field_map_and_stand(), (740, 2));
    assert_eq!(ready.entry.active_map, Some(740));
    assert_eq!(
        ready.entry.return_location.map(|point| point.map),
        Some(994)
    );
    assert_eq!(ready.state.config.startup_script(), Some((500, 1)));
    assert_eq!(ready.state.config.party(), [3, 0, 0, 0, 0]);
    assert_eq!(ready.state.config.world_clock().counters[0], 123_456);
    assert_eq!(
        ready.state.people.get(1).map(|person| person.armor_model()),
        Some(9),
        "reflect load data and run field copies personal ids 1..304"
    );
    Ok(())
}
