#[test]
fn memory_card_host_events_round_trip_and_validate_catalog() {
    use lycoris_engine::{message::save_load_window::SlotKind, session::SaveLoadHostEvent as E};
    let mut slots = [SlotKind::Empty; 99];
    slots[0] = SlotKind::Ready;
    slots[98] = SlotKind::Damaged;
    assert!(
        E::try_from(super::SaveLoadHostEventDto::Catalog {
            sequence: 1,
            result: Ok(vec![0; 99]),
            completed: vec![false; 98],
        })
        .is_err()
    );
    let events = vec![
        E::Catalog {
            sequence: 7,
            result: Ok(slots),
            completed: std::array::from_fn(|index| index == 0),
        },
        E::Catalog {
            sequence: 8,
            result: Err("directory failure".into()),
            completed: [false; 99],
        },
        E::Io {
            sequence: 9,
            result: Ok(()),
        },
        E::Io {
            sequence: 10,
            result: Err("write failure".into()),
        },
        E::Animation {
            sequence: 11,
            settled: true,
        },
        E::Close { sequence: 12 },
    ];
    for event in events {
        let bytes = serde_json::to_vec(&super::SaveLoadHostEventDto::from(event.clone())).unwrap();
        let dto = serde_json::from_slice::<super::SaveLoadHostEventDto>(&bytes).unwrap();
        assert_eq!(E::try_from(dto).unwrap(), event);
    }
    assert!(
        E::try_from(super::SaveLoadHostEventDto::Catalog {
            sequence: 1,
            result: Ok(vec![0; 98]),
            completed: vec![false; 99]
        })
        .is_err()
    );
    assert!(
        E::try_from(super::SaveLoadHostEventDto::Catalog {
            sequence: 1,
            result: Ok(vec![3; 99]),
            completed: vec![false; 99]
        })
        .is_err()
    );
}
use super::*;

#[test]
fn codec_round_trip_and_checksum_rejection() -> io::Result<()> {
    let transcript = ReplayTranscript {
        map_readiness: Vec::new(),
        bgm_credits: Vec::new(),
        version: REPLAY_TRANSCRIPT_VERSION,
        generation: 7,
        target_tick: 12,
        target_digest: "00".repeat(32),
        seed_source_revision: Some("fixture-revision".to_owned()),
        initial_config_flags: vec![(8000, true)],
        initial_playtime: Some(42),
        boundaries: vec![ReplayBoundary {
            tick: 12,
            movie_input: MovieInput::new(0),
            movie_feedback: Some(MovieFeedback {
                generation: 7,
                serial: 3,
                kind: MovieFeedbackKind::Omitted,
            }),
            pad: None,
            dissolve_capture: None,
            battle_capture: None,
            wide_display: None,
            dialogue_mode: Some(lycoris_engine::game_state::DialogueMode::TextOnly),
            sound_output: Some(1),
            battle_camera_homing: Some(true),
            settings_completion: Some(lycoris_engine::world::game_mode::CampSettingsCompletion {
                battle_camera_homing: Some(true),
                vibration: Some(lycoris_engine::world::game_mode::NativeVibrationOption {
                    enabled: true,
                    confirmation: false,
                }),
                request: lycoris_engine::world::game_mode::CampSettingsRequest {
                    sequence: 7,
                    opened_tick: 11,
                },
                outcome: lycoris_engine::world::game_mode::CampSettingsOutcome::End,
            }),
            window_inputs: Vec::new(),
            save_load_events: Vec::new(),
            title_after_reset: Some(false),
            title_sound_observation: Some([true, false, true].into()),
            primary_voice_source: Some(lycoris_engine::session::VoiceSourceSwitch {
                path: Some("jp.iso".into()),
            }),
            speaker_angles: Some(
                lycoris_engine::game_state::DEFAULT_SPEAKER_ANGLES.map(f32::to_bits),
            ),
            prepare_normal_save: true,
            native_save: Some(lycoris_engine::normal_save_native::NativeSaveRequest {
                slot: 99,
                timestamp: lycoris_engine::normal_save_native::NativeSaveTimestamp {
                    year: 2026,
                    month: 9,
                    day: 27,
                    hour: 12,
                    minute: 34,
                    second: 56,
                },
                encoding: lycoris_formats::save::SaveEncoding::Native,
                bgm_state: 2,
            }),
        }],
        accuracy_stop: Some(UnsupportedBehavior {
            finding: "SC17".to_owned(),
            form: "unowned loading manager bit 0x0040".to_owned(),
            tick: 13,
            opcode: Some(0x79),
            offset: Some(0x1c),
            slot: Some(2),
            script: Some(17),
        }),
    };
    let state = LycoState {
        format_version: FORMAT_VERSION,
        application_build: executable_identity()?,
        source: SourceIdentity {
            build: GameBuild::Debug,
            revision: "fixture-revision".to_owned(),
            fingerprint: None,
            original_hint: PathBuf::from("fixture"),
            leaf_hint: Some(PathBuf::from("fixture")),
        },
        launch: LaunchDto {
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
            session_seed: SeedDto::None,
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
            dual_voice_wait: false,
        },
        transcript: transcript.clone().into(),
        media: serde_json::json!({"frame": 12}),
        saved_tick: transcript.target_tick,
        saved_digest: transcript.target_digest.clone(),
        loaded_from: None,
    };
    let path = std::env::temp_dir().join(format!("lycoris-{}-codec.lycostate", std::process::id()));
    let _ = fs::remove_file(&path);
    write(&path, &state)?;
    let restored = read(&path)?;
    assert_eq!(restored.transcript()?, transcript);
    assert_eq!(restored.media(), &serde_json::json!({"frame": 12}));
    assert_eq!(restored.launch.dialogue_mode, 2);
    assert_eq!(restored.launch.sound_output, 3);
    assert_eq!(
        restored.launch.primary_voice_source,
        state.launch.primary_voice_source
    );
    let mut malformed = BoundaryDto::from(transcript.boundaries[0].clone());
    malformed.dialogue_mode = Some(3);
    assert_eq!(
        ReplayBoundary::try_from(malformed).unwrap_err().kind(),
        io::ErrorKind::InvalidData
    );

    let mut malformed_sound = BoundaryDto::from(transcript.boundaries[0].clone());
    malformed_sound.sound_output = Some(4);
    assert_eq!(
        ReplayBoundary::try_from(malformed_sound)
            .unwrap_err()
            .kind(),
        io::ErrorKind::InvalidData
    );
    assert!(decode_sound_output(4).is_err());

    let mut legacy_json = serde_json::to_value(&state).map_err(io::Error::other)?;
    if let Some(launch) = legacy_json.get_mut("launch").and_then(Value::as_object_mut) {
        launch.remove("dialogue_mode");
        launch.remove("sound_output");
        launch.remove("primary_voice_source");
    }
    legacy_json
        .get_mut("source")
        .and_then(Value::as_object_mut)
        .and_then(|source| source.remove("fingerprint"));
    legacy_json
        .get_mut("transcript")
        .and_then(Value::as_object_mut)
        .and_then(|transcript| transcript.remove("seed_source_revision"));
    legacy_json
        .get_mut("transcript")
        .and_then(Value::as_object_mut)
        .and_then(|transcript| transcript.remove("accuracy_stop"));
    legacy_json
        .get_mut("transcript")
        .and_then(Value::as_object_mut)
        .and_then(|transcript| transcript.remove("initial_playtime"));
    legacy_json
        .get_mut("transcript")
        .and_then(|transcript| transcript.get_mut("boundaries"))
        .and_then(Value::as_array_mut)
        .and_then(|boundaries| boundaries.first_mut())
        .and_then(Value::as_object_mut)
        .map(|boundary| {
            boundary.remove("prepare_normal_save");
            boundary.remove("dialogue_mode");
            boundary.remove("sound_output");
            boundary.remove("settings_completion");
            boundary.remove("title_after_reset");
        });
    let legacy: LycoState = serde_json::from_value(legacy_json).map_err(io::Error::other)?;
    assert_eq!(legacy.transcript()?.initial_playtime, None);
    assert!(!legacy.transcript()?.boundaries[0].prepare_normal_save);
    assert_eq!(legacy.launch.dialogue_mode, 0);
    assert_eq!(legacy.launch.sound_output, 0);
    assert!(legacy.transcript()?.boundaries[0].sound_output.is_none());
    assert!(legacy.launch.primary_voice_source.is_none());
    assert!(legacy.transcript()?.boundaries[0].dialogue_mode.is_none());
    assert!(
        legacy.transcript()?.boundaries[0]
            .title_after_reset
            .is_none()
    );
    assert!(
        legacy.transcript()?.boundaries[0]
            .settings_completion
            .is_none()
    );
    assert_eq!(
        legacy.transcript()?.seed_source_revision.as_deref(),
        Some("fixture-revision")
    );
    assert!(legacy.transcript()?.accuracy_stop.is_none());

    let mut damaged = fs::read(&path)?;
    let last = damaged.last_mut().ok_or_else(|| invalid("empty fixture"))?;
    *last ^= 1;
    fs::write(&path, damaged)?;
    let error = match read(&path) {
        Ok(_) => return Err(invalid("damaged lycostate was accepted")),
        Err(error) => error,
    };
    assert_eq!(error.kind(), io::ErrorKind::InvalidData);
    fs::remove_file(path)?;
    Ok(())
}

#[test]
fn previous_runtime_fingerprint_protocol_is_rejected_as_an_old_transcript() {
    let mut transcript = ReplayTranscript {
        map_readiness: Vec::new(),
        bgm_credits: Vec::new(),
        accuracy_stop: None,
        version: REPLAY_TRANSCRIPT_VERSION,
        generation: 1,
        target_tick: 0,
        target_digest: "00".repeat(32),
        seed_source_revision: None,
        initial_config_flags: Vec::new(),
        initial_playtime: None,
        boundaries: Vec::new(),
    };
    validate_transcript(&transcript).unwrap();
    transcript.version -= 1;
    let error = validate_transcript(&transcript).unwrap_err();
    assert!(
        error
            .to_string()
            .contains("unsupported replay transcript version")
    );
}
