use crate::common;

use lycoris_core::{DiskIndex, GameBuild, Tick, sha256::Sha256};
use lycoris_engine::{
    checkpoint::CheckpointLimits,
    dynamics::NodeChannels,
    game_state::{ITEM_PARAMETER_BYTES, ReadySessionSeed, SeedSource, SessionSeed},
    inventory::ItemInfo,
    personal::{PERSONAL_BYTES, PERSONAL_COUNT},
    session::{PlaybackSession, PreparedEvent, SessionOptions},
    world::{EventAssets, World},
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

fn node_name(value: &str) -> [u8; 16] {
    let mut out = [0; 16];
    for (destination, source) in out.iter_mut().zip(value.bytes()) {
        *destination = source;
    }
    out
}

#[derive(Default)]
struct WeaponAssets;
impl EventAssets for WeaponAssets {
    fn package_facts(
        &mut self,
        _: DiskIndex,
    ) -> io::Result<Option<lycoris_engine::world::PackageFacts>> {
        Ok(Some(common::no_optional_actor_facts()))
    }

    fn actor_node_tree(
        &mut self,
        _disk: DiskIndex,
        _selector: Option<u8>,
    ) -> io::Result<Option<Arc<lycoris_engine::particles::tree::Hierarchy>>> {
        Ok(Some(Arc::new((
            vec![node_name("root"), node_name("Weapon10")],
            vec![
                NodeChannels {
                    position: [0.0; 3],
                    rotation: [0.0, 0.0, 0.0, 1.0],
                    scale: [0.0; 3],
                    pivot: lycoris_engine::dynamics::IDENTITY,
                    runtime_root: true,
                },
                NodeChannels {
                    position: [10.0, 20.0, 30.0],
                    rotation: [0.0, 0.0, 0.0, 1.0],
                    scale: [1.0; 3],
                    pivot: lycoris_engine::dynamics::IDENTITY,
                    runtime_root: false,
                },
            ],
            vec![None, Some(0)],
            vec![0; 2],
        ))))
    }
}

// Real counted source admission; the short replay observes pending model
// development, not a fabricated immediately attached render handler.
struct CountedWeaponAssets;
impl CountedWeaponAssets {
    fn model_bytes() -> Arc<[u8]> {
        let mut packet = b"Kods".to_vec();
        packet.extend_from_slice(&8u32.to_le_bytes());
        packet.resize(40, 255);
        for (member, data) in [
            (0, b"attributes".as_slice()),
            (1, b"model".as_slice()),
            (7, b"Kods\0\0\0\0".as_slice()),
        ] {
            let offset = (packet.len() - 40) as u32;
            packet[8 + member * 4..12 + member * 4].copy_from_slice(&offset.to_le_bytes());
            packet.extend_from_slice(b"SLZ\0");
            packet.extend_from_slice(&(data.len() as u32).to_le_bytes());
            packet.extend_from_slice(&(data.len() as u32).to_le_bytes());
            packet.extend_from_slice(&0u32.to_le_bytes());
            packet.extend_from_slice(data);
        }
        packet.into()
    }
}
impl EventAssets for CountedWeaponAssets {
    fn package_facts(
        &mut self,
        _: DiskIndex,
    ) -> io::Result<Option<lycoris_engine::world::PackageFacts>> {
        Ok(Some(common::no_optional_actor_facts()))
    }

    fn model_reads_idle(&self) -> Option<bool> {
        Some(true)
    }
    fn actor_node_tree(
        &mut self,
        disk: DiskIndex,
        selector: Option<u8>,
    ) -> io::Result<Option<Arc<lycoris_engine::particles::tree::Hierarchy>>> {
        WeaponAssets.actor_node_tree(disk, selector)
    }
    fn character_file_source_owned(&self) -> bool {
        true
    }
    fn character_file_span(
        &mut self,
        character: u16,
        kind: u8,
        _: u16,
    ) -> io::Result<Option<lycoris_engine::character_files::SourceSpan>> {
        Ok(
            matches!(kind, 0 | 6).then_some(lycoris_engine::character_files::SourceSpan {
                disk: u32::from(character),
                offset: 0,
                length: Self::model_bytes().len() as u64,
            }),
        )
    }
    fn prepare_character_file(
        &mut self,
        _: lycoris_engine::character_files::SourceSpan,
    ) -> io::Result<Option<Arc<[u8]>>> {
        Ok(Some(Self::model_bytes()))
    }
}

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
fn world_provenance_cache_detects_in_place_mutation_and_checkpoint_restore() -> io::Result<()> {
    let (_, items) = parameter_tables();
    let revision = "r".repeat(778_426);
    let original = ready(&SessionSeed::blank(GameBuild::Debug, revision, items)?)?;
    let mut changed = original.clone();
    // Keep length and capacity unchanged: a pointer/length cache key would
    // miss this mutation, while the complete equality guard must reject it.
    changed
        .provenance
        .source_revision
        .replace_range(389_213..389_214, "s");

    let mut world = World::new(GameBuild::Debug, options().policy);
    world.install_session_seed(original.clone());
    let first = world.seeded_digest("snapshot".to_owned());
    assert_eq!(world.seeded_digest("snapshot".to_owned()), first);

    world.session_seed = Some(changed.clone());
    let changed_digest = world.seeded_digest("snapshot".to_owned());
    assert_ne!(changed_digest, first);
    let mut fresh = World::new(GameBuild::Debug, options().policy);
    fresh.install_session_seed(changed);
    assert_eq!(
        fresh.seeded_digest("snapshot".to_owned()),
        changed_digest,
        "a cache miss must equal a fresh world's digest"
    );

    // `WorldState::restore` replaces this public field in the same way. The
    // old cache entry must therefore validate the restored complete value.
    world.session_seed = Some(original);
    assert_eq!(world.seeded_digest("snapshot".to_owned()), first);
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
fn r1_and_r2_share_state_but_expose_the_proved_field_destinations() -> io::Result<()> {
    let (people, items) = parameter_tables();
    let r1 = SessionSeed::fresh_r1(
        GameBuild::Debug,
        "seed-test".to_owned(),
        &people,
        items.clone(),
    )?;
    let r2 = SessionSeed::debug_r2(GameBuild::Debug, "seed-test".to_owned(), &people, items)?;
    let r1 = r1.ready().ok_or_else(|| io::Error::other("missing R1"))?;
    let r2 = r2.ready().ok_or_else(|| io::Error::other("missing R2"))?;
    assert_eq!(r1.entry.active_map, Some(754));
    assert_eq!(r1.entry.return_location, None);
    assert_eq!(r1.entry.global_status & 0x40, 0);
    assert_eq!(r2.entry.active_map, Some(994));
    assert_eq!(r2.entry.global_status & 0x40, 0x40);
    assert_eq!(
        r2.entry
            .return_location
            .map(|value| (value.map, value.position)),
        Some((754, [-173, 0, 247])),
        "OpeningTitleRun R2 tail 0x003B6BC0..0x003B6C14"
    );
    assert_eq!(r1.state.people, r2.state.people);
    assert_eq!(r1.state.flags, r2.state.flags);
    Ok(())
}

#[test]
fn seeded_world_uses_personal_armour_and_equipped_rows() -> io::Result<()> {
    let (_, items) = parameter_tables();
    let mut seed = SessionSeed::blank(GameBuild::Debug, "seed-test".to_owned(), items)?;
    let ready = seed
        .ready_mut()
        .ok_or_else(|| io::Error::other("blank seed was not ready"))?;
    ready.state.config.set_current_character(1);
    ready.state.config.set_party([1, 0, 0, 0, 0]);
    let jack = ready
        .state
        .people
        .get_mut(1)
        .ok_or_else(|| io::Error::other("missing Jack"))?;
    jack.set_armor_model(3);
    jack.inventory.second[0] = ItemInfo([81, 0, 1, 1]);
    jack.inventory.second[1] = ItemInfo([0x52, 0x01, 1, 0]);

    let mut words = vec![0, 0];

    words.extend(command(0x20, 1, &[1, 1, 0xff]));

    words.extend(command(0x1a, 3, &[1, 338 | (1 << 16)]));
    words.extend(command(0x20, 1, &[1, 1, 0xff]));

    words.extend(command(0x1a, 0x81, &[1, 81]));
    words.extend(command(0, 0, &[]));

    let mut session = PlaybackSession::start_seeded(
        prepared(&words),
        Box::new(CountedWeaponAssets),
        options(),
        &seed,
    )?;
    session.advance(5)?;
    let actor = session
        .world()
        .actors
        .iter()
        .next()
        .ok_or_else(|| io::Error::other("Jack actor was not created"))?;
    assert_eq!(actor.modelling_selector, Some(1));
    assert_eq!(actor.equipped, [81, 338]);
    let jack = session
        .persistent_state()
        .and_then(|state| state.people.get(1))
        .ok_or_else(|| io::Error::other("running Jack state absent"))?;
    assert_eq!(jack.armor_model(), 1);
    assert_eq!(jack.inventory.second[1].0[3] & 1, 1);
    Ok(())
}

#[test]
fn equipped_weapon_becomes_a_bone_attached_character() -> io::Result<()> {
    let (_, items) = parameter_tables();
    let mut seed = SessionSeed::blank(GameBuild::Debug, "seed-test".to_owned(), items)?;
    let ready = seed
        .ready_mut()
        .ok_or_else(|| io::Error::other("blank seed was not ready"))?;
    ready.state.config.set_current_character(1);
    let jack = ready
        .state
        .people
        .get_mut(1)
        .ok_or_else(|| io::Error::other("missing Jack"))?;
    jack.set_armor_model(1);
    jack.inventory.second[0] = ItemInfo([81, 0, 1, 1]);
    let mut words = vec![0, 0];
    words.extend(command(0x20, 1, &[1, 1, 0xff]));

    words.extend(command(0x03, 0, &[2 | (8 << 16)]));
    words.extend(command(0x22, 1, &[1]));
    words.extend(command(0x1a, 0x81, &[1, 81]));
    // Keep the script alive while the child model develops and the equipment
    // manager attaches it; advance() stops as soon as the script completes.
    words.extend(command(0x03, 0, &[2 | (8 << 16)]));
    words.extend(command(0x03, 0, &[1, 3]));
    words.extend(command(0, 0, &[]));
    let mut session = PlaybackSession::start_seeded(
        prepared(&words),
        Box::new(CountedWeaponAssets),
        options(),
        &seed,
    )?;
    session.advance(30)?;
    let weapon = session
        .world()
        .actors
        .iter()
        .find(|actor| actor.equipment_item == Some(81))
        .ok_or_else(|| io::Error::other("equipped weapon actor absent"))?;
    assert_eq!(weapon.number, 3001);
    assert_eq!(weapon.modelling_selector, Some(1));
    assert_eq!(
        weapon.placement.position.as_array(),
        [10.0, 20.0, 30.0],
        "chara equipment element run attaches Weapon10"
    );
    Ok(())
}

#[test]
fn fresh_junzaburo_equipment_uses_the_general_item_table_path() -> io::Result<()> {
    fn displayed_weapon(seed: &SessionSeed) -> io::Result<(u32, u8)> {
        let mut words = vec![0, 0];
        words.extend(command(0x20, 1, &[92, 1, 1]));
        words.extend(command(0x22, 1, &[92]));
        words.extend(command(0x1a, 0x81, &[92, 0x0100_0000]));
        words.extend(command(0, 0, &[]));
        let mut session = PlaybackSession::start_seeded(
            prepared(&words),
            Box::new(CountedWeaponAssets),
            options(),
            seed,
        )?;
        session.advance(4)?;
        let weapon = session
            .world()
            .actors
            .iter()
            .find(|actor| actor.equipment_item.is_some())
            .ok_or_else(|| io::Error::other("Junzaburo equipment child absent"))?;
        let parent = session.world().actors.find(92, 0).unwrap();
        let list = session
            .world()
            .equipment_lists
            .get(usize::from(parent.index))
            .unwrap();
        let element = list
            .elements()
            .iter()
            .find(|element| element.models[0].character == Some(weapon.id))
            .unwrap();
        let key = lycoris_engine::model_resources::Key {
            character: weapon.number as u16,
            selector: 1,
        };
        assert_eq!(
            session
                .world()
                .model_resources
                .model(key)
                .unwrap()
                .references,
            2,
            "element and child each own one model reference"
        );
        let linked = lycoris_engine::model_resources::Key {
            selector: 0x1801,
            ..key
        };
        assert_eq!(
            session
                .world()
                .model_resources
                .animation(linked)
                .unwrap()
                .references,
            2,
            "element and child each own one linked-animation reference"
        );
        assert!(
            !weapon.data_attached,
            "short replay must retain pending native development"
        );
        assert!(weapon.shared_model_load.is_some_and(|mask| mask & 1 != 0));
        Ok((weapon.number, element.attachment_code))
    }

    let (people, items) = parameter_tables();
    let fresh = SessionSeed::fresh_r1(
        GameBuild::Debug,
        "seed-test".to_owned(),
        &people,
        items.clone(),
    )?;
    assert_eq!(displayed_weapon(&fresh)?.0, 3164);

    let mut changed = fresh.clone();
    let person = changed
        .ready_mut()
        .and_then(|ready| ready.state.people.get_mut(92))
        .ok_or_else(|| io::Error::other("changed seed has no Junzaburo"))?;
    person.inventory.second[0] = ItemInfo([81, 0, 1, 1]);
    let (entity, attachment_code) = displayed_weapon(&changed)?;
    assert_eq!(entity, 3001);
    assert_eq!(
        attachment_code, 10,
        "general item table supplies Weapon10 attachment code"
    );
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
fn uninitialized_and_explicit_blank_are_distinct() -> io::Result<()> {
    let words = [0, 0, header(0, 0, 0)];
    let error = PlaybackSession::start_seeded(
        prepared(&words),
        Box::new(NoAssets),
        options(),
        &SessionSeed::Uninitialized,
    )
    .err()
    .ok_or_else(|| io::Error::other("uninitialized seed unexpectedly started"))?;
    assert_eq!(error.kind(), io::ErrorKind::InvalidInput);
    let (_, items) = parameter_tables();
    let blank = SessionSeed::blank(GameBuild::Debug, "seed-test".to_owned(), items)?;
    let mut session =
        PlaybackSession::start_seeded(prepared(&words), Box::new(NoAssets), options(), &blank)?;
    let outcome = session.run()?;
    assert!(!outcome.digest.is_empty());
    assert_eq!(
        session.session_seed().map(|seed| seed.provenance.source),
        Some(SeedSource::Blank)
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

#[test]
fn imported_japanese_seed_maps_native_records_and_rejects_other_layouts() -> io::Result<()> {
    use lycoris_formats::save::{JAPAN_LAYOUT, PERSONAL_OFFSET, USA_LAYOUT};
    let (_, items) = parameter_tables();
    let mut image = vec![0; JAPAN_LAYOUT.total_size];
    image[0x80 + 0x830..0x80 + 0x832].copy_from_slice(&1u16.to_le_bytes());
    for id in [1, 304] {
        let start = PERSONAL_OFFSET + id * JAPAN_LAYOUT.personal_stride;
        image[start + 0x2c..start + 0x3c].fill(id as u8);
        image[start + 0x4c..start + 0x50].copy_from_slice(&(id as u32 * 100).to_le_bytes());
        image[start + 0x67] = (id % 17) as u8;
        image[start + 0x22b] = 0xe3;
    }
    let seed = SessionSeed::imported(GameBuild::Japan, "seed-test".into(), &image, items.clone())?;
    let ready = seed.ready().unwrap();
    assert_eq!(ready.provenance.build, GameBuild::Japan);
    for id in [1, 304] {
        let person = ready.state.people.get(id).unwrap();
        assert_eq!(person.money(), id * 100);
        assert_eq!(person.armor_model(), (id % 17) as u8);
        assert_eq!(&person.prefix()[0x3c..0x4c], &[0; 16]);
        assert_eq!(person.to_bytes()[0x23b], 0xe3);
    }
    assert!(
        SessionSeed::imported(GameBuild::Usa, "seed-test".into(), &image, items.clone()).is_err()
    );
    assert!(
        SessionSeed::imported(
            GameBuild::Japan,
            "seed-test".into(),
            &vec![0; USA_LAYOUT.total_size],
            items.clone()
        )
        .is_err()
    );
    assert!(
        SessionSeed::imported(GameBuild::Debug, "seed-test".into(), &image, items.clone()).is_err()
    );
    assert!(
        SessionSeed::imported(
            GameBuild::Japan,
            "seed-test".into(),
            &image[..image.len() - 1],
            items
        )
        .is_err()
    );
    Ok(())
}
