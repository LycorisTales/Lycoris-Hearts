use lycoris_core::{DiskIndex, GameBuild};
use lycoris_engine::game_state::{ITEM_PARAMETER_BYTES, SeedSource};
use lycoris_formats::{revision::SourceRevision, source::AssetSource};
use lycoris_session_assets::{SourceAssets, session_initializer::InitializerAssets};
use std::{collections::BTreeMap, io, path::Path};

struct Source {
    files: BTreeMap<DiskIndex, Vec<u8>>,
}

impl AssetSource for Source {
    fn revision(&self) -> io::Result<SourceRevision> {
        Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "in-memory test source",
        ))
    }

    fn indices(&self) -> Vec<DiskIndex> {
        self.files.keys().copied().collect()
    }

    fn size(&self, index: DiskIndex) -> io::Result<u64> {
        self.files
            .get(&index)
            .map(|bytes| bytes.len() as u64)
            .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "fixture file absent"))
    }

    fn read_range(&self, index: DiskIndex, offset: u64, length: u64) -> io::Result<Vec<u8>> {
        let bytes = self
            .files
            .get(&index)
            .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "fixture file absent"))?;
        let start = usize::try_from(offset).map_err(io::Error::other)?;
        let length = usize::try_from(length).map_err(io::Error::other)?;
        let end = start
            .checked_add(length)
            .ok_or_else(|| io::Error::other("fixture range overflow"))?;
        bytes
            .get(start..end)
            .map(ToOwned::to_owned)
            .ok_or_else(|| io::Error::new(io::ErrorKind::UnexpectedEof, "fixture range"))
    }
}

fn datacenter_index() -> Vec<u8> {
    const SLOTS: u32 = 10;
    const EXTERNAL_ENTRIES: u32 = 802;
    let mut index = Vec::new();
    index.extend_from_slice(b"Kods");
    index.extend_from_slice(&SLOTS.to_le_bytes());
    for slot in 0..SLOTS {
        let raw = if slot == 0 || slot == 9 {
            0u32
        } else {
            u32::MAX
        };
        index.extend_from_slice(&raw.to_le_bytes());
    }
    index.extend_from_slice(b"Kods");
    index.extend_from_slice(&EXTERNAL_ENTRIES.to_le_bytes());
    for _ in 0..EXTERNAL_ENTRIES {
        index.extend_from_slice(&u32::MAX.to_le_bytes());
    }
    index
}

fn stored_slz(bytes: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(16 + bytes.len());
    out.extend_from_slice(b"SLZ\0");
    out.extend_from_slice(&(bytes.len() as u32).to_le_bytes());
    out.extend_from_slice(&(bytes.len() as u32).to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(bytes);
    out
}

#[test]
fn bounded_parameter_loader_builds_source_qualified_presets() -> io::Result<()> {
    let mut people = vec![0; 305 * 0x23c];
    people[0x23c + 0x77] = 1;
    let items = vec![0; ITEM_PARAMETER_BYTES];
    let source = Source {
        files: BTreeMap::from([
            (DiskIndex(5), datacenter_index()),
            (DiskIndex(18), stored_slz(&people)),
            (DiskIndex(23), stored_slz(&items)),
        ]),
    };
    let assets = InitializerAssets::load(&source, GameBuild::Debug, "fixture-revision".to_owned())?;
    assert_eq!(assets.character_parameters(), people);
    assert_eq!(assets.item_parameters(), items);
    let blank = assets.blank()?;
    assert_eq!(
        blank.ready().map(|seed| seed.provenance.source),
        Some(SeedSource::Blank)
    );
    let r1 = assets.fresh_r1()?;
    assert_eq!(
        r1.ready().map(|seed| seed.entry.active_map),
        Some(Some(754))
    );
    let r2 = assets.debug_r2()?;
    assert_eq!(
        r2.ready().map(|seed| seed.entry.active_map),
        Some(Some(994))
    );
    Ok(())
}

#[test]
fn shipped_usa_parameter_hashes_match_when_game_data_is_present() -> io::Result<()> {
    let Ok(path) = std::env::var("LYCORIS_GAME_PATH") else {
        return Ok(());
    };
    let (assets, build, _) = SourceAssets::open(Path::new(&path))?;
    if build != GameBuild::Usa {
        return Ok(());
    }
    let initializer = assets.session_initializer_assets()?;
    let parameters = initializer.character_parameters();
    for id in [1usize, 304] {
        let start = id * 0x23c + 0x84;
        assert!(
            parameters[start..id * 0x23c + 0x23c]
                .iter()
                .all(|byte| *byte == 0),
            "file-18 inventory for character {id} must be empty before event 800/2"
        );
    }
    let r1 = initializer.fresh_r1()?;
    let ready = r1
        .ready()
        .ok_or_else(|| io::Error::other("shipped R1 seed was not ready"))?;
    assert_eq!(
        ready.provenance.character_parameters_sha256.as_deref(),
        Some("a3780a46477a4602c98e10749f3e0401fce8be3bf477224e5baa568125f87b95")
    );
    assert_eq!(
        ready.provenance.item_parameters_sha256,
        "5d9532403c20e18d4a793efd952609cbc631fa5cb130c08535abb8558c8586a8"
    );
    Ok(())
}

#[test]
fn japanese_roster_records_widen_into_the_transcribed_layout() -> io::Result<()> {
    const JP_STRIDE: usize = 0x22c;
    let mut people = vec![0u8; 305 * JP_STRIDE];
    // Character 1: a name of eight words, Money 100 at the Japanese +0x4C, an
    // armour selector at the Japanese +0x67, and item 823 in the first slot of
    // the ten-entry bank at the Japanese +0x74.
    let record = JP_STRIDE;
    for word in 0..8u16 {
        let at = record + 0x2c + usize::from(word) * 2;
        people[at..at + 2].copy_from_slice(&(0x0041 + word).to_le_bytes());
    }
    people[record + 0x4c..record + 0x50].copy_from_slice(&100u32.to_le_bytes());
    people[record + 0x67] = 1;
    people[record + 0x74..record + 0x76].copy_from_slice(&823u16.to_le_bytes());
    people[record + 0x76] = 3;
    // And one entry in the hundred-entry bank at the Japanese +0x9C.
    people[record + 0x9c..record + 0x9e].copy_from_slice(&282u16.to_le_bytes());

    let items = vec![0; ITEM_PARAMETER_BYTES];
    let source = Source {
        files: BTreeMap::from([
            (DiskIndex(5), datacenter_index()),
            (DiskIndex(18), stored_slz(&people)),
            (DiskIndex(23), stored_slz(&items)),
        ]),
    };
    let assets = InitializerAssets::load(&source, GameBuild::Japan, "fixture-revision".to_owned())?;
    let widened = assets.character_parameters();
    assert_eq!(
        widened.len(),
        305 * 0x23c,
        "the widened table is the transcribed record's own length"
    );
    let at = 0x23c;
    // The name keeps its offset and its eight words, and the eight words the
    // Japanese record does not carry are zero — a name is NUL-terminated, so
    // nothing decodes differently.
    for word in 0..8u16 {
        let start = at + 0x2c + usize::from(word) * 2;
        assert_eq!(
            u16::from_le_bytes([widened[start], widened[start + 1]]),
            0x0041 + word
        );
    }
    assert!(widened[at + 0x3c..at + 0x4c].iter().all(|byte| *byte == 0));
    assert_eq!(
        u32::from_le_bytes([
            widened[at + 0x5c],
            widened[at + 0x5d],
            widened[at + 0x5e],
            widened[at + 0x5f],
        ]),
        100,
        "Japanese +0x4C Money must land on the transcribed +0x5C"
    );
    assert_eq!(widened[at + 0x77], 1, "armour selector +0x67 -> +0x77");
    assert_eq!(
        u16::from_le_bytes([widened[at + 0x84], widened[at + 0x85]]),
        823,
        "the ten-entry bank +0x74 -> +0x84"
    );
    assert_eq!(widened[at + 0x86], 3);
    assert_eq!(
        u16::from_le_bytes([widened[at + 0xac], widened[at + 0xad]]),
        282,
        "the hundred-entry bank +0x9C -> +0xAC"
    );

    Ok(())
}

/// Each supplied disc image initializes from its own tables and identifies
/// its build from source metadata.
#[test]
fn supplied_disc_images_initialise_from_their_own_tables() -> io::Result<()> {
    for (name, build) in [
        ("LYCORIS_USA_ISO", GameBuild::Usa),
        ("LYCORIS_JAPAN_ISO", GameBuild::Japan),
        // A modified USA disc: its own tables differ from the retail ones and
        // it must still initialise.
        ("LYCORIS_ALTERNATE_USA_ISO", GameBuild::Usa),
    ] {
        let Some(path) = std::env::var_os(name).map(std::path::PathBuf::from) else {
            continue;
        };
        let (assets, identified, _) = SourceAssets::open(&path)?;
        assert_eq!(identified, build, "{name} identifies from its own evidence");
        let initializer = assets.session_initializer_assets()?;
        let (seed, report) = initializer.fresh_r1_executed()?;
        assert!(report.finished, "{name}: event 800/2 ran to completion");
        assert_eq!(
            report.ticks, 3,
            "{name}: the immediate header prologue precedes three ordinary Run calls"
        );
        assert!(
            report.inventory_add > 0 && report.equipment_updates > 0,
            "{name}: the disc's own 800/2 wrote inventory and equipment"
        );
        let ready = seed
            .ready()
            .ok_or_else(|| io::Error::other(format!("{name} produced no ready seed")))?;
        assert_eq!(ready.entry.active_map, Some(754));
        assert_eq!(ready.state.config.party()[0], 1);
        let (r2_seed, r2_report) = initializer.debug_r2_executed()?;
        assert!(r2_report.finished);
        let r2 = r2_seed
            .ready()
            .ok_or_else(|| io::Error::other("R2 produced no ready seed"))?;
        assert_eq!(r2.entry.active_map, Some(994));
        assert_eq!(r2.entry.global_status, 0x40);
        let returned = r2
            .entry
            .return_location
            .ok_or_else(|| io::Error::other("R2 return location missing"))?;
        assert_eq!(returned.map, 754);
        assert_eq!(returned.position, [-173, 0, 247]);
        assert_eq!(r2.state.config.return_location(), returned);
        assert_eq!(r2.entry.hero_position, ready.entry.hero_position);
        assert_eq!(r2.entry.hero_posture, ready.entry.hero_posture);
        let mut world = lycoris_engine::world::World::new(
            build,
            lycoris_engine::world::PlaybackPolicy::default(),
        );
        world.install_session_seed(r2.clone());
        let installed = world
            .session_seed
            .as_ref()
            .ok_or_else(|| io::Error::other("R2 world seed missing"))?;
        assert_eq!(installed.entry.global_status, 0x40);
        assert_eq!(installed.state.config.return_location(), returned);
    }
    Ok(())
}

/// Original USA 800/2's opening grants are identical for R1 and R2. They must
/// reach the same personal records the sell window reads, survive map script0,
/// and restore through a field checkpoint without a second initializer run.
#[test]
#[ignore = "requires original USA source through LYCORIS_GAME_PATH"]
fn source_r1_r2_initialize_sellable_inventory_and_preserve_it_through_field_seek() -> io::Result<()>
{
    use lycoris_core::{Tick, sha256::Sha256};
    use lycoris_engine::{
        flags::EventFlags,
        game_state::PersistentGameState,
        message::item_select_data::{ItemSelectData, build_rows, shop_transaction},
        profile::GameProfile,
        rng::EngineRandom,
        session::{
            DiscoveryLimits, EventEntry, LAYOUT_VERSION, PlaybackSession, PreparedEvent,
            PreparedIdentity, SessionOptions,
        },
        world::EventAssets,
    };
    use lycoris_formats::item_parameters::ItemParameters;

    fn assert_initial_items(
        state: &PersistentGameState,
        table: &ItemParameters<'_>,
    ) -> io::Result<()> {
        let jack = state
            .people
            .get(1)
            .ok_or_else(|| io::Error::other("Jack absent"))?;
        let rows = jack
            .inventory
            .entries()
            .map(|entry| (entry.item(), entry.quantity(), entry.flags()))
            .collect::<Vec<_>>();
        // 800/2 offsets0x14..0x94, independently corroborated by the native
        // Jack's Place state. These values are acceptance data only.
        assert_eq!(
            rows,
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
            ]
        );
        assert_eq!(jack.money(), 100);
        let sale = build_rows(
            table,
            ItemSelectData {
                source: jack,
                recipient: None,
                owned_by: Some(jack),
                subtype: 9,
                variant: 0,
                discount_percent: 100,
            },
        )?;
        let herb = sale
            .iter()
            .find(|row| row.item == 823)
            .ok_or_else(|| io::Error::other("authored Herb Extract absent from sell window"))?;
        assert_eq!((herb.count, herb.maximum_quantity, herb.owned), (2, 2, 2));
        assert!(herb.enabled);
        assert_eq!(
            herb.price,
            u32::from_le_bytes(table.record(823)?.bytes()[16..20].try_into().unwrap())
        );
        // Confirm that this is the real transaction backing state too: one
        // sold unit removes exactly one grant and adds the source's price.
        let mut customer = jack.clone();
        shop_transaction(
            table,
            &mut customer,
            false,
            herb.item,
            1,
            herb.price,
            herb.source_slot,
        )?;
        assert_eq!(customer.inventory.one_item_num(table, 823)?, 1);
        assert_eq!(customer.money(), 100 + herb.price);
        Ok(())
    }

    let path = std::env::var("LYCORIS_GAME_PATH").map_err(io::Error::other)?;
    for source in [SeedSource::FreshR1, SeedSource::DebugR2] {
        let (mut assets, build, revision) = SourceAssets::open(Path::new(&path))?;
        assert_eq!(build, GameBuild::Usa);
        let initializer = assets.session_initializer_assets()?;
        let script = initializer
            .title_script()
            .ok_or_else(|| io::Error::other("800/2 absent"))?;
        assert_eq!(
            Sha256::digest_hex(script),
            "35cf6970a11b463d850fdafe9f22cd3f32d27d3ce7fe5e5323e83fe9834caf3d"
        );
        assert_eq!(
            script[4] & 1,
            1,
            "800/2 has the native immediate-entry flag"
        );
        assert_eq!(
            initializer.names().and_then(|names| names.item_name(823)),
            Some("Herb Extract")
        );
        let (seed, report) = match source {
            SeedSource::FreshR1 => initializer.fresh_r1_executed()?,
            SeedSource::DebugR2 => initializer.debug_r2_executed()?,
            _ => unreachable!(),
        };
        assert!(report.finished, "{source:?}: {report:?}");
        assert_eq!(report.inventory_add, 995, "{source:?}");
        assert_eq!(report.equipment_updates, 502, "{source:?}");
        assert_eq!(report.parameter_writes, 2, "{source:?}");
        assert_eq!(report.parameter_conditions_unowned, 0, "{source:?}");
        assert!(report.notes.is_empty(), "{source:?}: {:?}", report.notes);
        let ready = seed
            .ready()
            .ok_or_else(|| io::Error::other("initializer missing"))?;
        let table = ItemParameters::parse(initializer.item_parameters(), 1024)?;
        assert_initial_items(&ready.state, &table)?;
        assert_eq!(ready.initializer.jack_inventory_rows, 10);
        // Inventory is already represented in the profile persistence format;
        // roundtrip its actual records instead of re-seeding missing items.
        let profile = GameProfile::parse(&GameProfile::capture(&ready.state).to_text())?;
        let mut restored = PersistentGameState::blank()?;
        profile.apply(&mut restored)?;
        assert_initial_items(&restored, &table)?;
        let map = ready
            .entry
            .active_map
            .ok_or_else(|| io::Error::other("map absent"))?;
        assert_eq!(
            map,
            if source == SeedSource::FreshR1 {
                754
            } else {
                994
            }
        );
        assets.prepare_map_for_script(map, || false)?;
        let payload = assets
            .map_script(map, 0)?
            .ok_or_else(|| io::Error::other("map initializer absent"))?;
        let mut prepared = PreparedEvent::discover_with_files(
            PreparedIdentity {
                source_revision: revision,
                build,
                semantic_version: env!("CARGO_PKG_VERSION"),
                layout_version: LAYOUT_VERSION,
            },
            EventEntry {
                file: map as i32,
                script: 0,
                mode: 3,
                schedule_percent: 0.0,
            },
            payload,
            DiscoveryLimits::default(),
            |entry| match (entry.map, entry.mode) {
                (Some(map), 3) => assets.map_script(map, entry.script),
                (_, 1) => assets.event_script(entry.file.unwrap_or(map as i32), entry.script),
                _ => Ok(None),
            },
        )?;
        prepared.add_map_dependency(map);
        assets.prewarm(&prepared.dependencies, || false)?;
        let mut options = SessionOptions::new(
            EventFlags::from_words([0; 256]),
            EngineRandom::from_seed(17),
        );
        options.checkpoints.interval = 30;
        let mut session = PlaybackSession::start_field(prepared, Box::new(assets), options, &seed)?;
        for _ in 0..120 {
            session.run()?;
        }
        let after = session
            .persistent_state()
            .ok_or_else(|| io::Error::other("field state absent"))?
            .clone();
        assert_initial_items(&after, &table)?;
        session.seek(Tick(0), |_| false)?;
        assert_initial_items(session.persistent_state().unwrap(), &table)?;
        session.seek(Tick(120), |_| false)?;
        assert_eq!(session.persistent_state(), Some(&after));
        assert_initial_items(session.persistent_state().unwrap(), &table)?;
        eprintln!(
            "INITIALIZER_INVENTORY source={source:?} map={map} adds={} equips={} parameter_writes={} jack_rows=10 herb_extract=2 money=100 sell_enabled=true profile_roundtrip=true field_tick=120 seek_restored=true",
            report.inventory_add, report.equipment_updates, report.parameter_writes
        );
    }
    Ok(())
}

#[test]
#[ignore = "requires a game source through LYCORIS_GAME_PATH"]
fn ordinary_new_game_runs_source_initializer_without_debug_entry_literals() -> io::Result<()> {
    use lycoris_engine::{
        flags::EventFlags,
        rng::EngineRandom,
        session::{
            DiscoveryLimits, EventEntry, LAYOUT_VERSION, PlaybackSession, PreparedEvent,
            PreparedIdentity, SessionOptions,
        },
        world::EventAssets,
    };
    let path = std::env::var("LYCORIS_GAME_PATH").map_err(io::Error::other)?;
    let (mut assets, build, revision) = SourceAssets::open(Path::new(&path))?;
    assert!(matches!(build, GameBuild::Usa | GameBuild::Japan));
    let (seed, report) = assets.session_initializer_assets()?.new_game_executed()?;
    assert!(report.finished);
    assert_eq!(report.parameter_conditions_unowned, 0);
    assert!(report.inventory_add > 0);
    let ready = seed.ready().expect("completed seed");
    assert_eq!(ready.provenance.source, SeedSource::NewGame);
    assert_eq!(ready.state.config.current_character(), 1);
    assert_eq!(ready.state.config.party(), [1, 0, 0, 0, 0]);
    assert_eq!(ready.state.config.startup_script(), Some((500, 1)));
    assert_eq!(ready.entry.active_map, None);
    assert_eq!(ready.entry.return_location, None);
    assert_eq!(ready.state.config.world_clock().counters, [0, 0]);
    assert_eq!(ready.state.config.hero_position(), [0; 4]);
    assert!(!ready.state.flags.get(928));
    assert!(!ready.state.flags.get(929));

    let payload = assets
        .event_script(500, 1)?
        .ok_or_else(|| io::Error::other("New Game startup script missing"))?;
    let prepared = PreparedEvent::discover_with_files(
        PreparedIdentity {
            source_revision: revision,
            build,
            semantic_version: env!("CARGO_PKG_VERSION"),
            layout_version: LAYOUT_VERSION,
        },
        EventEntry {
            file: 500,
            script: 1,
            mode: 1,
            schedule_percent: 0.0,
        },
        payload,
        DiscoveryLimits::default(),
        |entry| match (entry.map, entry.mode) {
            (Some(map), 3) => assets.map_script(map, entry.script),
            (_, 1) => assets.event_script(entry.file.unwrap_or(500), entry.script),
            _ => Ok(None),
        },
    )?;
    assets.prewarm(&prepared.dependencies, || false)?;
    let options = SessionOptions::new(
        EventFlags::from_words([0; 256]),
        EngineRandom::from_seed(17),
    );
    let mut session = PlaybackSession::start_field(prepared, Box::new(assets), options, &seed)?;
    assert!(session.is_field());
    for _ in 0..180 {
        session.run()?;
        assert!(
            session.accuracy_stop().is_none(),
            "{:?}",
            session.accuracy_stop()
        );
    }
    assert_eq!(session.tick().0, 180);
    assert!(session.persistent_state().is_some());
    Ok(())
}
#[test]
#[ignore = "requires read-only USA source and supplied native completed save"]
fn completed_save_source_strong_and_continue_reflection() -> io::Result<()> {
    let path = std::env::var("LYCORIS_GAME_PATH").map_err(io::Error::other)?;
    let (assets, build, _) = SourceAssets::open(Path::new(&path))?;
    assert_eq!(build, GameBuild::Usa);
    let reference = std::env::var_os("LYCORIS_COMPLETED_SAVE")
        .ok_or_else(|| io::Error::other("LYCORIS_COMPLETED_SAVE required"))?;
    let bytes = std::fs::read(reference)?;
    let save = lycoris_engine::normal_save::decode(&bytes)?;
    assert_eq!(save.native_header_crc, Some(0x49a1fe38));
    assert!(save.state.flags.get(458));
    let assets = assets.session_initializer_assets()?;
    let strong = assets.from_strong_save(&save)?;
    let ready = strong.ready().expect("source initialized Strong state");
    assert_eq!(ready.provenance.source, SeedSource::NewGame);
    assert_eq!(ready.state.config.startup_script(), Some((500, 1)));
    assert_eq!(ready.entry.active_map, None);
    assert_eq!(
        ready.entry.hero_position,
        ready.state.config.hero_position()
    );
    assert_eq!(ready.entry.hero_posture, ready.state.config.hero_posture());
    assert_eq!(ready.state.config.world_clock().counters, [0, 0]);
    assert_eq!(ready.state.config.party(), [1, 0, 0, 0, 0]);
    assert!(!ready.state.flags.get(458));
    assert_eq!(ready.state.global_values[64], 0x49a1fe38);
    assert_eq!(
        ready.state.people.get(1).unwrap().money(),
        save.state.people.get(1).unwrap().money()
    );
    let mut native = save.clone();
    native.state.flags.set(10, true);
    native.state.flags.set(98, true);
    let continued = assets.from_normal_save(&native)?;
    let ready = continued.ready().unwrap();
    assert!(!ready.state.flags.get(10));
    assert!(ready.state.flags.get(98) && ready.state.flags.get(458));
    assert_eq!(ready.state.global_values[64], 0x49a1fe38);
    assert_eq!(
        ready.state.config.world_clock(),
        native.state.config.world_clock()
    );
    assert_eq!(
        ready.entry.hero_position,
        native.state.config.hero_position()
    );
    assert!(native.state.flags.get(10));
    Ok(())
}
