use super::*;
use lycoris_core::DiskIndex;
use lycoris_formats::{revision::SourceRevision, source::AssetSource};
use std::collections::BTreeMap;

struct TestSource {
    files: BTreeMap<DiskIndex, Vec<u8>>,
}

impl AssetSource for TestSource {
    fn revision(&self) -> io::Result<SourceRevision> {
        Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "in-memory profile test source",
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

fn stored_slz(bytes: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(16 + bytes.len());
    out.extend_from_slice(b"SLZ\0");
    out.extend_from_slice(&(bytes.len() as u32).to_le_bytes());
    out.extend_from_slice(&(bytes.len() as u32).to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(bytes);
    out
}

fn item_table() -> Arc<[u8]> {
    let mut bytes = vec![0u8; 1024 * 28];
    let weapon = 81 * 28;
    bytes[weapon..weapon + 2].copy_from_slice(&3001u16.to_le_bytes());
    bytes[weapon + 0x14] = 0x10;
    bytes[weapon + 0x16] = 0x08;
    let outfit = 338 * 28;
    bytes[outfit..outfit + 2].copy_from_slice(&1u16.to_le_bytes());
    bytes[outfit + 0x14] = 0x20;
    bytes[outfit + 0x16] = 0x08;
    Arc::from(bytes)
}

fn blank_seed(revision: &str) -> io::Result<SessionSeed> {
    SessionSeed::blank(GameBuild::Debug, revision.to_owned(), item_table())
}

fn datacenter_index() -> Vec<u8> {
    // Ten internal slots, four-byte entries, shift 0, no second table.
    const SLOTS: u32 = 10;
    // 800 and its terminator have to be addressable entries.
    const EXTERNAL_ENTRIES: u32 = 802;
    let mut index = Vec::new();
    index.extend_from_slice(b"Kods");
    index.extend_from_slice(&SLOTS.to_le_bytes());
    for slot in 0..SLOTS {
        // Slots 0 and 9 alias one empty external table; the rest are absent.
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

fn initializer(revision: &str) -> io::Result<LoadedInitializer> {
    initializer_for_build(revision, GameBuild::Debug)
}

fn initializer_for_build(revision: &str, build: GameBuild) -> io::Result<LoadedInitializer> {
    let stride = if build == GameBuild::Japan {
        0x22c
    } else {
        PERSONAL_BYTES
    };
    let people = vec![0; PERSONAL_COUNT * stride];
    let items = item_table();
    let source = TestSource {
        files: BTreeMap::from([
            (DiskIndex(5), datacenter_index()),
            (DiskIndex(18), stored_slz(&people)),
            (DiskIndex(23), stored_slz(&items)),
        ]),
    };
    let assets = InitializerAssets::load(&source, build, revision.to_owned())?;
    Ok(LoadedInitializer {
        assets,
        build,
        revision: revision.to_owned(),
    })
}

fn manager(seed: SessionSeed, revision: &str) -> io::Result<SessionProfiles> {
    Ok(SessionProfiles {
        source: Some(SourceQualifier {
            path: PathBuf::from("fixture"),
            build: GameBuild::Debug,
        }),
        initializer: Arc::new(Mutex::new(InitializerState::Ready(initializer(revision)?))),
        profile: seed,
        ..SessionProfiles::default()
    })
}

#[test]
fn play_prompts_only_for_uninitialized_state() -> io::Result<()> {
    let mut uninitialized = SessionProfiles::default();
    assert!(!uninitialized.request_play());
    assert!(uninitialized.prompt_open);
    let mut profiles = SessionProfiles {
        profile: blank_seed("revision-a")?,
        ..SessionProfiles::default()
    };
    profiles.prompt_open = false;
    assert!(profiles.request_play());
    assert!(!profiles.prompt_open);
    Ok(())
}

#[test]
fn observing_result_does_not_auto_commit() -> io::Result<()> {
    let mut profiles = SessionProfiles {
        profile: blank_seed("revision-a")?,
        ..SessionProfiles::default()
    };
    let original = profiles.profile.clone();
    let mut changed = profiles
        .profile
        .ready()
        .cloned()
        .ok_or_else(|| io::Error::other("test seed did not become ready"))?;
    changed.state.config.set_current_character(12);
    profiles.observe_result(Arc::new(changed));
    assert_eq!(profiles.profile, original);
    assert!(profiles.has_result());
    Ok(())
}

#[test]
fn source_change_invalidates_profile_and_runtime_branches() -> io::Result<()> {
    let mut profiles = SessionProfiles {
        profile: blank_seed("revision-a")?,
        continuation: Some(blank_seed("revision-a")?),
        result: Some(Arc::new(
            blank_seed("revision-a")?
                .ready()
                .cloned()
                .ok_or_else(|| io::Error::other("missing result seed"))?,
        )),
        ..SessionProfiles::default()
    };
    let missing_source = std::env::temp_dir().join(format!(
        "lycoris-missing-profile-source-{}-{}.iso",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_err(io::Error::other)?
            .as_nanos()
    ));
    assert!(!missing_source.exists());
    profiles.attach_source(missing_source, GameBuild::Debug);
    assert!(!profiles.is_initialized());
    assert!(profiles.continuation.is_none());
    assert!(profiles.result.is_none());
    Ok(())
}

#[test]
fn r1_and_r2_dispatch_to_distinct_title_entries() -> io::Result<()> {
    let loaded = initializer("revision-a")?;
    let r1 = loaded.assets.fresh_r1()?;
    let r2 = loaded.assets.debug_r2()?;
    assert_eq!(r1.ready().and_then(|seed| seed.entry.active_map), Some(754));
    assert_eq!(r2.ready().and_then(|seed| seed.entry.active_map), Some(994));
    assert_eq!(
        r2.ready()
            .and_then(|seed| seed.entry.return_location)
            .map(|location| location.map),
        Some(754)
    );
    Ok(())
}

#[test]
fn character_party_money_and_existing_equipment_are_validated() -> io::Result<()> {
    let mut seed = blank_seed("revision-a")?;
    let ready = seed
        .ready_mut()
        .ok_or_else(|| io::Error::other("missing seed"))?;
    let person = ready
        .state
        .people
        .get_mut(1)
        .ok_or_else(|| io::Error::other("missing person"))?;
    person.inventory.second[0] = ItemInfo([81, 0, 1, 0]);
    person.inventory.second[1] = ItemInfo([82, 0, 1, 0]);
    assert!(validate_character(0).is_err());
    assert!(validate_character(305).is_err());
    assert!(validate_character(1).is_ok());
    person.set_money(99_999_999);
    assert_eq!(person.money(), 99_999_999);
    let table = ItemParameters::parse(&ready.resources.item_parameters, 1024)?;
    edit_existing_bank(&mut person.inventory, &table, 81, 1, 2)?;
    assert_eq!(person.inventory.second[0].item(), 82);
    assert_eq!(person.inventory.second[1].item(), 81);
    assert_eq!(person.inventory.second[2].item(), 81);
    assert_eq!(person.inventory.second[1].0[3] & 1, 1);
    assert!(edit_existing_bank(&mut person.inventory, &table, 338, 2, 1).is_err());
    Ok(())
}

#[test]
fn restart_seed_clone_is_deterministic_and_isolated() -> io::Result<()> {
    let seed = blank_seed("revision-a")?;
    let profiles = manager(seed.clone(), "revision-a")?;
    let restart_a = profiles.seed_for_play()?;
    let mut runtime = profiles.seed_for_play()?;
    let ready = runtime
        .ready_mut()
        .ok_or_else(|| io::Error::other("missing seed"))?;
    ready.state.config.set_current_character(12);
    let restart_b = profiles.seed_for_play()?;
    assert_eq!(restart_a, restart_b);
    assert_ne!(runtime, restart_b);
    Ok(())
}

#[test]
fn imported_format_refuses_wrong_extent_before_decode() -> io::Result<()> {
    let loaded = initializer("revision-a")?;
    assert!(decode_import_payload(&loaded.assets, &[0u8; 64]).is_err());
    Ok(())
}

#[test]
fn native_import_uses_the_matching_regional_layout_and_rejects_other_sources() -> io::Result<()> {
    use lycoris_engine::{
        game_state::PersistentGameState,
        normal_save_native::{NativeSaveMetadata, NativeSaveTimestamp, encode_for_build},
    };
    use lycoris_formats::save::SaveEncoding;

    let mut state = PersistentGameState::blank()?;
    state.config.set_current_character(1);
    state.config.set_field_map_and_stand(150, 3);
    state.people.get_mut(1).unwrap().set_money(12345);
    state.people.get_mut(304).unwrap().prefix_mut()[0x83] = 0x57;
    let metadata = NativeSaveMetadata {
        slot: 1,
        playtime: 456,
        timestamp: NativeSaveTimestamp {
            year: 2026,
            month: 9,
            day: 29,
            hour: 1,
            minute: 2,
            second: 3,
        },
        bgm_bank: u16::MAX,
        bgm_bank2_track: 0,
    };
    for (build, other) in [
        (GameBuild::Usa, GameBuild::Japan),
        (GameBuild::Japan, GameBuild::Usa),
    ] {
        let matching = initializer_for_build("native-import", build)?;
        let different = initializer_for_build("native-import", other)?;
        for encoding in [SaveEncoding::Native, SaveEncoding::Plaintext] {
            let bytes = encode_for_build(&state, &metadata, build, &mut 123, encoding)?;
            let seed = decode_import_payload(&matching.assets, &bytes)?;
            let ready = seed.ready().unwrap();
            assert_eq!(ready.provenance.build, build);
            assert_eq!(ready.entry.active_map, Some(150));
            assert_eq!(ready.state.people.get(1).unwrap().money(), 12345);
            assert_eq!(ready.state.people.get(304).unwrap().prefix()[0x83], 0x57);
            assert!(decode_import_payload(&different.assets, &bytes).is_err());
            let saved = lycoris_engine::normal_save::decode(&bytes)?;
            let resumed = matching.assets.from_normal_save(&saved)?;
            let resumed = resumed.ready().unwrap();
            assert_eq!(resumed.provenance.build, build);
            assert_eq!(resumed.entry.active_map, Some(150));
            assert_eq!(
                resumed.state.global_values[64],
                saved.native_header_crc.unwrap()
            );
            assert_eq!(resumed.state.people.get(1).unwrap().money(), 12345);
            assert!(different.assets.from_normal_save(&saved).is_err());
            let mut damaged = bytes;
            damaged[0x100] ^= 1;
            assert!(decode_import_payload(&matching.assets, &damaged).is_err());
        }
    }
    Ok(())
}

#[test]
fn profile_large_folder_revision_round_trips_without_relaxing_string_budgets() -> io::Result<()> {
    let revision = "disc file metadata;".repeat(40_000);
    assert!(revision.len() > MAX_PROFILE_BYTES as usize);
    let loaded = initializer(&revision)?;
    let seed = dispatch_initializer(InitializerChoice::FreshDefaults, &loaded.assets)?;
    let bytes = encode_profile(seed.ready().unwrap())?;
    assert!(bytes.len() < MAX_PROFILE_BYTES as usize);
    assert_eq!(decode_profile(&bytes, &loaded)?, seed);
    let changed = initializer(&(revision + "changed"))?;
    assert!(decode_profile(&bytes, &changed).is_err());
    assert!(push_string(&mut Vec::new(), &"x".repeat(MAX_STRING_BYTES + 1)).is_err());
    Ok(())
}

#[test]
fn profile_legacy_literal_revision_remains_readable() -> io::Result<()> {
    let loaded = initializer("legacy-revision")?;
    let seed = dispatch_initializer(InitializerChoice::FreshDefaults, &loaded.assets)?;
    let mut bytes = encode_profile(seed.ready().unwrap())?;
    let mut reader = ProfileReader::new(&bytes);
    reader.take(PROFILE_MAGIC.len() + 4)?;
    reader.string()?;
    reader.take(2)?;
    let revision_start = reader.at;
    // Schema1 uses the same binary layout, with the literal revision here.
    let mut legacy_revision = Vec::new();
    push_string(&mut legacy_revision, &loaded.revision)?;
    bytes.splice(revision_start..revision_start + 4 + 64, legacy_revision);
    bytes[8..12].copy_from_slice(&1u32.to_le_bytes());
    assert_eq!(decode_profile(&bytes, &loaded)?, seed);
    assert!(decode_profile(&bytes, &initializer("changed")?).is_err());
    Ok(())
}

#[test]
#[ignore = "requires the original USA source and verification save"]
fn actual_usa_supplied_save_profile_round_trip() -> io::Result<()> {
    let path = std::env::var_os("LYCORIS_GAME_SOURCE")
        .ok_or_else(|| io::Error::other("source path required"))?;
    let save = std::env::var_os("LYCORIS_VERIFY_SAVE")
        .ok_or_else(|| io::Error::other("verification save path required"))?;
    let (assets, build, revision) = SourceAssets::open(Path::new(&path))?;
    assert_eq!(build, GameBuild::Usa);
    let loaded = LoadedInitializer {
        assets: assets.session_initializer_assets()?,
        build,
        revision,
    };
    let seed = decode_import_payload(&loaded.assets, &fs::read(save)?)?;
    let bytes = encode_profile(seed.ready().unwrap())?;
    println!(
        "actual USA revision_bytes={} profile_bytes={}",
        loaded.revision.len(),
        bytes.len()
    );
    assert_eq!(decode_profile(&bytes, &loaded)?, seed);
    Ok(())
}

#[test]
fn profile_round_trip_is_schema_build_and_revision_qualified() -> io::Result<()> {
    let loaded = initializer("revision-a")?;
    let seed = dispatch_initializer(InitializerChoice::FreshDefaults, &loaded.assets)?;
    let ready = seed
        .ready()
        .ok_or_else(|| io::Error::other("R1 seed is not ready"))?;
    let bytes = encode_profile(ready)?;
    assert_eq!(decode_profile(&bytes, &loaded)?, seed);

    let changed_revision = initializer("revision-b")?;
    assert!(decode_profile(&bytes, &changed_revision).is_err());
    let portable = decode_profile_for_restore(&bytes, &changed_revision)?;
    assert_eq!(
        portable
            .ready()
            .map(|ready| ready.provenance.source_revision.as_str()),
        Some("revision-b")
    );
    assert_eq!(
        portable.ready().map(|ready| &ready.state),
        seed.ready().map(|ready| &ready.state)
    );
    let mut changed_build = loaded.clone();
    changed_build.build = GameBuild::Usa;
    assert!(decode_profile(&bytes, &changed_build).is_err());
    assert!(decode_profile_for_restore(&bytes, &changed_build).is_err());
    let mut changed_schema = bytes;
    changed_schema[8..12].copy_from_slice(&(PROFILE_SCHEMA + 1).to_le_bytes());
    assert!(decode_profile(&changed_schema, &loaded).is_err());
    Ok(())
}

#[test]
fn editor_methods_apply_only_proved_ranges_to_next_play_profile() -> io::Result<()> {
    let seed = blank_seed("revision-a")?;
    let mut profiles = manager(seed, "revision-a")?;
    profiles.edit_current_character(12)?;
    profiles.edit_party([12, 1, 0, 0, 0])?;
    profiles.edit_money(12, 99_999_999)?;
    assert!(profiles.edit_money(12, 100_000_000).is_err());
    let ready = profiles
        .profile_ready()
        .ok_or_else(|| io::Error::other("edited profile is not ready"))?;
    assert_eq!(ready.state.config.current_character(), 12);
    assert_eq!(ready.state.config.party(), [12, 1, 0, 0, 0]);
    assert_eq!(
        ready.state.people.get(12).map(|person| person.money()),
        Some(99_999_999)
    );
    Ok(())
}
/// The Profile page's **Game start (fresh)** and the seed a Play actually
/// clones must be the same state, or the page is describing a game the
/// viewer does not run. They are the same object here by construction —
/// both come from [`fresh_seed`] — and this pins it against the real disc
/// and against the numbers `profile-report` prints on the command line.
///
/// Skips with a printed reason when `LYCORIS_GAME_PATH` is unset, so the
/// suite still runs without game data.
#[test]
fn the_pages_game_start_is_the_seed_a_play_starts_from() -> io::Result<()> {
    let Some(path) = std::env::var_os("LYCORIS_GAME_PATH") else {
        println!("skipped: LYCORIS_GAME_PATH is not set");
        return Ok(());
    };
    let path = PathBuf::from(path);
    let (assets, build, revision) = SourceAssets::open(&path)?;
    let loaded = LoadedInitializer {
        assets: assets.session_initializer_assets()?,
        build,
        revision,
    };

    // What the page shows, and what Play clones.
    let (page, note) = game_start_document(&loaded)?;
    assert!(
        note.is_none(),
        "the USA disc runs its own start-up: {note:?}"
    );
    let seed = dispatch_initializer(InitializerChoice::FreshDefaults, &loaded.assets)?;
    let ready = seed
        .ready()
        .ok_or_else(|| io::Error::other("the fresh seed is not ready"))?;
    let applied = GameProfile::capture(&ready.state);
    assert_eq!(
        page.characters, applied.characters,
        "the page and the session disagree about the characters"
    );
    assert_eq!(page.flags, applied.flags);
    assert_eq!(page.global_values, applied.global_values);
    assert_eq!(page.party, applied.party);
    assert_eq!(page.current_character, applied.current_character);
    assert_eq!(page.clock, applied.clock);

    // …and both are the numbers `profile-report` prints.
    assert_eq!(applied.party, Some([1, 0, 0, 0, 0]));
    assert_eq!(applied.current_character, Some(1));
    assert_eq!(applied.flags.values().filter(|set| **set).count(), 119);
    assert_eq!(applied.global_values.get(&17), Some(&1));
    assert_eq!(applied.characters.len(), 304);
    let field = |character: u32, key: &str| -> Option<i64> {
        applied
            .characters
            .get(&character)
            .and_then(|entry| entry.fields.get(key))
            .copied()
    };
    let bank = |character: u32, special: bool| -> Vec<(u16, u8, u8)> {
        applied
            .characters
            .get(&character)
            .and_then(|entry| {
                if special {
                    entry.special_bank.as_ref()
                } else {
                    entry.normal_bank.as_ref()
                }
            })
            .map(|rows| {
                rows.iter()
                    .map(|row| (row.item, row.quantity, row.flags))
                    .collect()
            })
            .unwrap_or_default()
    };
    // Jack.
    assert_eq!(field(1, "money"), Some(100));
    assert_eq!(field(1, "hp"), Some(89));
    assert_eq!(field(1, "hp_max"), Some(89));
    assert_eq!(field(1, "attack"), Some(25));
    assert_eq!(field(1, "defence"), Some(30));
    assert_eq!(bank(1, true), vec![(2, 1, 0), (7, 1, 0)]);
    assert_eq!(
        bank(1, false),
        vec![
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

    assert_eq!(field(2, "money"), None);
    assert_eq!(field(2, "hp"), Some(206));
    assert_eq!(field(2, "hp_max"), Some(206));
    assert_eq!(
        bank(2, false),
        vec![
            (202, 1, 1),
            (340, 1, 1),
            (618, 1, 1),
            (867, 1, 2),
            (845, 1, 2)
        ]
    );
    assert!(bank(2, true).is_empty());
    // Character 92 — the record whose second row the old static table did
    // not have at all.
    assert_eq!(field(92, "money"), None);
    assert_eq!(field(92, "hp"), Some(204));
    assert_eq!(field(92, "hp_max"), Some(204));
    assert_eq!(bank(92, false), vec![(282, 1, 1), (823, 1, 2)]);

    // The page names people with the game's own roster, not with numbers.
    let roster = crate::profile_model::roster_names(loaded.assets.character_parameters());
    assert_eq!(roster.len(), PERSONAL_COUNT);
    let named = roster.iter().filter(|name| !name.is_empty()).count();
    println!("roster: {named} of {PERSONAL_COUNT} records are named");
    for character in [1usize, 2, 92, 280] {
        println!("  {character}: {:?}", roster.get(character));
    }
    assert!(named > 250, "the roster should name almost every record");
    assert_eq!(roster.get(1).map(String::as_str), Some("Jack"));
    assert_eq!(roster.get(280).map(String::as_str), Some("Adele"));

    // Applying the page's own document to the seed it came from changes
    // nothing, which is the "Apply to the next Play with the unchanged
    // Game start" case.
    let mut clone = seed.clone();
    let target = clone
        .ready_mut()
        .ok_or_else(|| io::Error::other("clone is not ready"))?;
    let report = page.apply(&mut target.state)?;
    assert!(report.corrections.is_empty(), "{:?}", report.corrections);
    assert_eq!(&target.state, &ready.state, "an unchanged apply is a no-op");
    Ok(())
}

/// The generated document is kept under the config directory and keyed by
/// the source it came from, so the next run does not run the title script
/// again and a different disc never sees another disc's cache.
#[test]
#[ignore = "requires LYCORIS_GAME_PATH USA source; uses an isolated child-process config directory"]
fn the_game_start_document_is_cached_under_the_config_dir() -> io::Result<()> {
    use crate::profile_model as model;
    const CHILD_DIRECTORY: &str = "LYCORIS_PROFILE_CACHE_TEST_CHILD";
    const COMPLETED: &str = "cache-test-completed";

    let path = std::env::var_os("LYCORIS_GAME_PATH")
        .ok_or_else(|| io::Error::other("LYCORIS_GAME_PATH is required"))?;
    let path = fs::canonicalize(path)?;
    let Some(directory) = std::env::var_os(CHILD_DIRECTORY) else {
        let temporary = fs::canonicalize(std::env::temp_dir())?;
        let directory = temporary.join(format!(
            "lycoris-profile-cache-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_err(io::Error::other)?
                .as_nanos()
        ));
        fs::create_dir(&directory)?;
        let directory = fs::canonicalize(directory)?;
        if directory.parent() != Some(temporary.as_path()) {
            return Err(io::Error::other(
                "temporary cache directory escaped its parent",
            ));
        }
        let result = (|| -> io::Result<()> {
            // A separate process gives config lookup its own environment without
            // changing variables used by concurrently running tests.
            let module = module_path!()
                .split_once("::")
                .map_or(module_path!(), |(_, module)| module);
            let test = format!("{module}::the_game_start_document_is_cached_under_the_config_dir");
            let output = std::process::Command::new(std::env::current_exe()?)
                .args(["--exact", &test, "--ignored", "--nocapture"])
                .env(CHILD_DIRECTORY, &directory)
                .env("LYCORIS_GAME_PATH", &path)
                .env("APPDATA", directory.join("config"))
                .env("LOCALAPPDATA", directory.join("local"))
                .env("XDG_CONFIG_HOME", directory.join("config"))
                .env("HOME", directory.join("home"))
                .env("USERPROFILE", directory.join("home"))
                .output()?;
            if !output.status.success() || !directory.join(COMPLETED).is_file() {
                return Err(io::Error::other(format!(
                    "isolated profile cache test failed ({}):\n{}\n{}",
                    output.status,
                    String::from_utf8_lossy(&output.stdout),
                    String::from_utf8_lossy(&output.stderr)
                )));
            }
            Ok(())
        })();
        // The unique directory was created by this invocation and verified as
        // an immediate child of the system temporary directory above.
        let cleanup = fs::remove_dir_all(&directory);
        return result.and(cleanup);
    };
    let directory = fs::canonicalize(directory)?;
    let configured = crate::config::config_dir()
        .ok_or_else(|| io::Error::other("isolated config directory is unavailable"))?;
    assert_eq!(configured, directory.join("config").join("Lycoris Tales"));
    let (assets, build, revision) = SourceAssets::open(&path)?;
    assert_eq!(build, GameBuild::Usa);
    let loaded = LoadedInitializer {
        assets: assets.session_initializer_assets()?,
        build,
        revision,
    };
    let identity = model::source_identity(&format!("{:?}", loaded.build), &loaded.revision);
    let cache = model::cached_game_start_path(&identity)
        .ok_or_else(|| io::Error::other("isolated cache path is unavailable"))?;
    assert!(cache.starts_with(&configured));
    assert!(!cache.exists(), "the cache must start empty");
    let first = build_presets(&loaded);
    assert_eq!(first.identity, identity);
    assert!(first.game_start.is_some(), "{}", first.status);
    assert!(cache.is_file(), "{} was not written", cache.display());
    let generated = fs::read(&cache)?;
    let second = build_presets(&loaded);
    assert_eq!(second.game_start, first.game_start);
    assert!(second.status.contains("cache"), "{}", second.status);
    assert_eq!(
        fs::read(&cache)?,
        generated,
        "a cache hit rewrote the document"
    );
    fs::write(directory.join(COMPLETED), b"passed")?;
    Ok(())
}
