use super::*;

fn launch() -> LaunchDto {
    LaunchDto {
        dialogue_mode: 2,
        sound_output: 3,
        speaker_angles: None,
        file: 650,
        script: 1,
        mode: 1,
        seed: 2,
        fast_seed: Some(3),
        current_character: 1,
        widescreen: true,
        world_clock_start_ticks: 4,
        ticks: None,
        witness: None,
        fast_forward: None,
        capture_hold: None,
        window_capture_holds: Vec::new(),
        window_capture_fast_forward_lead: None,
        preload_trigger_map: false,
        starting_map: Some(144),
        session_seed: SeedDto::Ready(RawBytes(vec![0x81, 0x02, 0xff])),
        field_entry: Some(SeedSourceDto::FreshR1),
        normal_playtime: Some(42),
        title_save_available: None,
        title_resume_flags: None,
        debug_block: false,
        player_attached: true,
        window_auto_confirm: None,
        message_auto_advance: false,
        voice_source_2: None,
        primary_voice_source: Some(PathBuf::from("fixture-japanese")),
        primary_voice_plan: Default::default(),
        dual_voice_wait: false,
    }
}

/// Deterministic bytes that do not compress away and mostly lie above 0x7f,
/// where a MessagePack number array would need two bytes per value.
fn noise(count: usize, seed: u32) -> Vec<u8> {
    let mut state = seed;
    (0..count)
        .map(|_| {
            state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            (state >> 24) as u8 | 0x80
        })
        .collect()
}

fn fixture(snapshot: Vec<u8>) -> io::Result<LycoState> {
    Ok(LycoState {
        format_version: FORMAT_VERSION,
        application_build: executable_identity()?,
        source: SourceIdentity {
            build: GameBuild::Debug,
            revision: "fixture-revision".to_owned(),
            fingerprint: None,
            original_hint: PathBuf::from("fixture"),
            leaf_hint: Some(PathBuf::from("fixture")),
        },
        mods: crate::mods_load::ModSet::default(),
        launch: launch(),
        saved_tick: 12,
        saved_digest: "ab".repeat(32),
        saved_generation: 7,
        media: serde_json::json!({
            "field_mode": true,
            "black": 0.25,
            "media": {"persistence": null}
        }),
        snapshot: RawBytes(snapshot),
        loaded_from: None,
    })
}

fn temporary(name: &str) -> PathBuf {
    std::env::temp_dir().join(format!("lycoris-{}-{name}.lycostate", std::process::id()))
}

/// The container around an already encoded MessagePack body.
fn container(version: u32, body: &[u8]) -> io::Result<Vec<u8>> {
    let mut encoder = GzEncoder::new(Vec::new(), Compression::fast());
    encoder.write_all(body)?;
    let compressed = encoder.finish()?;
    let mut bytes = Vec::new();
    bytes.extend_from_slice(MAGIC);
    bytes.extend_from_slice(&version.to_le_bytes());
    bytes.extend_from_slice(&(compressed.len() as u64).to_le_bytes());
    bytes.extend_from_slice(&(body.len() as u64).to_le_bytes());
    bytes.extend_from_slice(&[0; 64]);
    bytes.extend_from_slice(&compressed);
    Ok(bytes)
}

fn position(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack
        .windows(needle.len())
        .position(|window| window == needle)
}

#[test]
fn snapshot_state_round_trips_with_raw_binary_fields() -> io::Result<()> {
    let snapshot = noise(256 * 1024, 7);
    let state = fixture(snapshot.clone())?;
    let path = temporary("codec");
    let _ = fs::remove_file(&path);
    write(&path, &state)?;

    // Header: magic, version, body length, decoded length, reserved zeros.
    let file = fs::read(&path)?;
    assert_eq!(&file[..MAGIC.len()], MAGIC);
    let mut cursor = MAGIC.len();
    assert_eq!(take_u32(&file, &mut cursor)?, FORMAT_VERSION);
    let compressed_len = take_u64(&file, &mut cursor)?;
    let decoded_len = take_u64(&file, &mut cursor)?;
    assert_eq!(take(&file, &mut cursor, 64)?, &[0; 64][..]);
    assert_eq!(cursor, HEADER_BYTES);
    assert_eq!(HEADER_BYTES as u64 + compressed_len, file.len() as u64);
    let mut body = Vec::new();
    GzDecoder::new(&file[HEADER_BYTES..]).read_to_end(&mut body)?;
    assert_eq!(body.len() as u64, decoded_len);
    // Named fields, and the snapshot stored verbatim as MessagePack binary
    // (bin32), not as a number array. No AA history is saved.
    assert!(position(&body, b"saved_digest").is_some());
    assert!(position(&body, b"host_aa").is_none());
    let at = position(&body, &snapshot).ok_or_else(|| invalid("snapshot is not raw"))?;
    assert_eq!(body[at - 5], 0xc6);
    assert_eq!(body[at - 4..at], (snapshot.len() as u32).to_be_bytes());

    let mut restored = read(&path)?;
    assert_eq!(restored.loaded_from.as_deref(), Some(path.as_path()));
    assert_eq!(restored.saved_tick(), 12);
    assert_eq!(restored.saved_digest(), "ab".repeat(32));
    assert_eq!(restored.saved_generation(), 7);
    assert_eq!(restored.media(), state.media());
    assert_eq!(restored.snapshot_bytes(), snapshot.as_slice());
    assert_eq!(restored.launch.dialogue_mode, 2);
    assert_eq!(restored.launch.sound_output, 3);
    assert_eq!(
        restored.launch.primary_voice_source,
        state.launch.primary_voice_source
    );
    assert!(matches!(
        &restored.launch.session_seed,
        SeedDto::Ready(RawBytes(bytes)) if bytes == &[0x81, 0x02, 0xff]
    ));
    let taken = restored.take_session_snapshot();
    assert_eq!(
        (taken.tick, taken.digest.as_str(), taken.generation),
        (12, "ab".repeat(32).as_str(), 7)
    );
    assert_eq!(taken.bytes, snapshot);
    assert!(
        write(&path, &restored).is_err(),
        "a state without its snapshot is not written"
    );

    // gzip's CRC32 and length trailer refuse damage.
    let mut damaged = file.clone();
    let last = damaged.last_mut().ok_or_else(|| invalid("empty fixture"))?;
    *last ^= 1;
    fs::write(&path, damaged)?;
    assert!(read(&path).is_err(), "damaged lycostate was accepted");
    fs::remove_file(path)?;
    Ok(())
}

#[test]
fn older_container_versions_are_refused() -> io::Result<()> {
    let state = fixture(vec![1, 2, 3])?;
    let body = rmp_serde::to_vec_named(&state).map_err(io::Error::other)?;
    let path = temporary("version");
    fs::write(&path, container(1, &body)?)?;
    let error = read(&path).expect_err("a version 1 container");
    assert!(
        error
            .to_string()
            .contains("unsupported lycostate container version 1")
    );
    fs::write(&path, container(FORMAT_VERSION, &body)?)?;
    assert_eq!(read(&path)?.snapshot_bytes(), &[1, 2, 3]);
    fs::remove_file(path)?;
    Ok(())
}

#[test]
fn absent_optional_fields_load_as_defaults_and_unknown_fields_are_ignored() -> io::Result<()> {
    let state = fixture(vec![9; 16])?;
    let mut value = serde_json::to_value(&state).map_err(io::Error::other)?;
    let object = value
        .as_object_mut()
        .ok_or_else(|| invalid("state is not a map"))?;
    object.remove("saved_generation");
    object.insert("a_later_field".into(), serde_json::json!({"kept": false}));
    if let Some(launch) = object.get_mut("launch").and_then(Value::as_object_mut) {
        launch.remove("dialogue_mode");
        launch.remove("sound_output");
        launch.remove("primary_voice_source");
    }
    // A JSON-built value carries the snapshot as a number array; loading
    // accepts that too.
    let body = rmp_serde::to_vec_named(&value).map_err(io::Error::other)?;
    let path = temporary("defaults");
    fs::write(&path, container(FORMAT_VERSION, &body)?)?;
    let restored = read(&path)?;
    fs::remove_file(path)?;
    assert_eq!(restored.saved_generation(), 0);
    assert_eq!(restored.snapshot_bytes(), &[9; 16]);
    assert_eq!(restored.launch.dialogue_mode, 0);
    assert_eq!(restored.launch.sound_output, 0);
    assert!(restored.launch.primary_voice_source.is_none());
    Ok(())
}

#[test]
fn malformed_envelopes_are_refused() -> io::Result<()> {
    let mut state = fixture(vec![1])?;
    state.saved_digest = "not a digest".into();
    let path = temporary("malformed");
    assert!(write(&path, &state).is_err());
    let mut state = fixture(Vec::new())?;
    assert!(write(&path, &state).is_err());
    state.snapshot = RawBytes(vec![1]);
    state.format_version = FORMAT_VERSION + 1;
    assert!(write(&path, &state).is_err());
    assert!(!path.exists());
    assert!(decode_sound_output(4).is_err());
    assert!(decode_dialogue_mode(3).is_err());
    Ok(())
}

fn title_request(game_path: PathBuf) -> PlayRequest {
    PlayRequest {
        game_path,
        file: 990,
        script: u32::from(lycoris_engine::boot::TITLE_SCRIPT),
        mode: 3,
        seed: 7,
        fast_seed: Some(0),
        current_character: 1,
        widescreen: false,
        dialogue_mode: Default::default(),
        sound_output: 0,
        speaker_angles: None,
        world_clock_start_ticks: 0,
        ticks: None,
        witness: None,
        fast_forward: None,
        capture_hold: None,
        window_capture_holds: Vec::new(),
        window_capture_fast_forward_lead: None,
        preload_trigger_map: false,
        starting_map: Some(990),
        session_seed: None,
        field_entry: None,
        normal_playtime: None,
        title_save_available: Some(false),
        title_resume_flags: None,
        debug_block: false,
        player_attached: false,
        window_auto_confirm: None,
        message_auto_advance: false,
        primary_voice_source: None,
        primary_voice_plan: Default::default(),
        voice_source_2: None,
        dual_voice_wait: false,
    }
}

fn run_ticks(
    session: &mut lycoris_engine::session::PlaybackSession,
    ticks: u64,
) -> io::Result<String> {
    let mut digest = String::new();
    for _ in 0..ticks {
        digest = session.run()?.digest;
    }
    Ok(digest)
}

/// Source-backed: `LYCORIS_GAME_PATH=game_iso/game.iso cargo test -p lycoris-app
/// snapshot_round_trip -- --ignored`. Saves the title and a fresh R1 field
/// through a `.lycostate` file, installs each into a fresh session and checks
/// that the continued run reaches the uninterrupted run's digest.
#[test]
#[ignore = "reads the game source named by LYCORIS_GAME_PATH"]
fn snapshot_round_trip_continues_like_an_uninterrupted_run() -> io::Result<()> {
    const SAVED: u64 = 300;
    const CONTINUED: u64 = 300;
    let Some(game) = std::env::var_os("LYCORIS_GAME_PATH") else {
        return Ok(());
    };
    let title = title_request(PathBuf::from(&game));
    let mut field = title_request(PathBuf::from(&game));
    field.field_entry = Some(SeedSource::FreshR1);
    field.normal_playtime = Some(0);
    field.title_save_available = None;
    for (name, request) in [("title", title), ("field", field)] {
        let start = |request: &PlayRequest| {
            crate::playback::start_session_with_preparation(request, || false, None)
                .map(|(session, _)| session)
        };
        // Uninterrupted reference.
        let mut reference = start(&request)?;
        run_ticks(&mut reference, SAVED)?;
        let reference_digest = run_ticks(&mut reference, CONTINUED)?;
        drop(reference);

        // Export at SAVED; exporting does not change the running session.
        let mut source = start(&request)?;
        run_ticks(&mut source, SAVED)?;
        let export = source.export_snapshot(lycoris_snapshot::CODEC)?;
        assert_eq!(export.tick, SAVED, "{name}");
        source.resume_bgm_after_export()?;
        assert_eq!(
            run_ticks(&mut source, CONTINUED)?,
            reference_digest,
            "{name}: export changed the running session"
        );
        drop(source);

        let state = LycoState::capture(
            &request,
            SessionSnapshot {
                tick: export.tick,
                digest: export.digest.clone(),
                generation: 0,
                bytes: export.bytes,
            },
            serde_json::json!({"fixture": name}),
        )?;
        let path = temporary(&format!("round-trip-{name}"));
        let _ = fs::remove_file(&path);
        write(&path, &state)?;
        drop(state);
        let mut loaded = read(&path)?;
        eprintln!(
            "{name}: snapshot {} bytes, file {} bytes",
            loaded.snapshot_bytes().len(),
            fs::metadata(&path)?.len()
        );
        fs::remove_file(&path)?;

        // The capture check: install into a fresh session, compare digests.
        let check = loaded.verify_in_fresh_session(None)?;
        assert!(check.matches(), "{name}: {check:?}");

        // A load: install, then continue from the saved tick.
        let (restore_request, _) = loaded.restore_request(None)?;
        let snapshot = loaded.take_session_snapshot();
        let mut restored = start(&restore_request)?;
        let installing = std::time::Instant::now();
        let installed = restored.install_snapshot(&snapshot.bytes, lycoris_snapshot::CODEC)?;
        eprintln!("{name}: installed in {:?}", installing.elapsed());
        assert_eq!(installed.tick, SAVED, "{name}");
        assert_eq!(restored.tick().0, SAVED, "{name}");
        restored.resume_bgm_after_export()?;
        assert_eq!(
            run_ticks(&mut restored, CONTINUED)?,
            reference_digest,
            "{name}: the restored session diverged"
        );
    }
    Ok(())
}

#[test]
fn a_state_saved_with_other_mods_is_refused_naming_them() -> io::Result<()> {
    let mut state = fixture(vec![1, 2, 3])?;
    state.mods = crate::mods_load::ModSet {
        mods: vec![crate::mods_load::ModRecord {
            key: "X".to_owned(),
            version: "1.0".to_owned(),
        }],
        fingerprint: Some("ab".repeat(32)),
    };
    let error = state
        .restore_request(None)
        .err()
        .map(|error| error.to_string())
        .unwrap_or_default();
    assert_eq!(
        error,
        "This state was saved with mods X 1.0; now active: none."
    );
    Ok(())
}
