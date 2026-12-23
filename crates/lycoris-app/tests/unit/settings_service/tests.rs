use super::*;
use crate::game_settings::ControlsMode;
use std::sync::atomic::{AtomicU64, Ordering};

struct Profile {
    root: PathBuf,
    fixture_root: PathBuf,
    current: PathBuf,
}

impl Profile {
    fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let workspace = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../..")
            .canonicalize()
            .unwrap();
        let fixture_root = workspace.join("target/test-fixtures/settings-service");
        fs::create_dir_all(&fixture_root).unwrap();
        let fixture_root = fixture_root.canonicalize().unwrap();
        assert!(fixture_root.starts_with(&workspace));
        let timestamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = fixture_root.join(format!(
            "{}-{timestamp}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&root).unwrap();
        Self {
            current: root.join("Lycoris Hearts"),
            root,
            fixture_root,
        }
    }
    fn write(&self, game: &[u8], app: &[u8]) {
        fs::create_dir_all(&self.current).unwrap();
        fs::write(self.current.join(GAME_FILE), game).unwrap();
        fs::write(self.current.join(APP_FILE), app).unwrap();
    }
    fn service(&self) -> SettingsService {
        SettingsService::load_from_dir(Some(self.current.clone()), SettingsOverrides::default())
    }
    fn stored(&self) -> SettingsBundle {
        self.service().persisted().clone()
    }
}

impl Drop for Profile {
    fn drop(&mut self) {
        let root = self.root.canonicalize().unwrap();
        assert!(root.starts_with(&self.fixture_root) && root != self.fixture_root);
        fs::remove_dir_all(root).unwrap();
    }
}

struct Effects {
    state: SettingsBundle,
    fail_preflight: bool,
    fail_apply: bool,
    fail_rollback: bool,
    rollback_calls: usize,
    preflight_target: Option<SettingsBundle>,
    corrupt_backup: Option<PathBuf>,
}

impl Effects {
    fn new(service: &SettingsService) -> Self {
        Self {
            state: service.effective().clone(),
            fail_preflight: false,
            fail_apply: false,
            fail_rollback: false,
            rollback_calls: 0,
            preflight_target: None,
            corrupt_backup: None,
        }
    }
}
impl SettingsEffects for Effects {
    fn preflight(&mut self, _previous: &SettingsBundle, target: &SettingsBundle) -> io::Result<()> {
        self.preflight_target = Some(target.clone());
        if self.fail_preflight {
            return Err(io::Error::other("synthetic preflight refusal"));
        }
        Ok(())
    }
    fn apply(&mut self, target: &SettingsBundle) -> io::Result<()> {
        self.state = target.clone();
        if let Some(path) = self.corrupt_backup.take() {
            fs::write(path, b"damaged backup").unwrap();
        }
        if self.fail_apply {
            return Err(io::Error::other(
                "synthetic apply refusal after partial effect",
            ));
        }
        Ok(())
    }
    fn rollback(&mut self, previous: &SettingsBundle) -> io::Result<()> {
        self.rollback_calls += 1;
        if self.fail_rollback {
            return Err(io::Error::other("synthetic effect rollback refusal"));
        }
        self.state = previous.clone();
        Ok(())
    }
}

fn source_fixture(profile: &Profile, name: &str) -> PathBuf {
    let path = profile.root.join(name);
    fs::write(&path, b"source identity fixture").unwrap();
    path
}

#[test]
fn forgetting_a_recent_game_updates_startup_and_the_next_launch() {
    let profile = Profile::new();
    let first = source_fixture(&profile, "first.iso");
    let last = source_fixture(&profile, "last.iso");
    let mut service = profile.service();
    let mut effects = Effects::new(&service);
    let mut session = service.begin_session(SettingsCaller::Startup);
    session.draft.game.note_recent_source(&first);
    session.draft.game.note_recent_source(&last);
    session.draft.game.boot_source = Some(last.clone());
    service.save(&mut session, &mut effects).unwrap();
    assert_eq!(
        effects.state.game.recent_games(),
        [last.clone(), first.clone()]
    );

    let mut session = service.begin_session(SettingsCaller::Startup);
    session.draft.game.forget_recent_source(&first);
    service.save(&mut session, &mut effects).unwrap();
    assert_eq!(effects.state.game.recent_games(), [last.clone()]);
    assert_eq!(
        effects.state.game.remembered_boot_source(),
        Some(last.as_path())
    );

    let mut session = service.begin_session(SettingsCaller::Startup);
    session.draft.game.forget_recent_source(&last);
    service.save(&mut session, &mut effects).unwrap();
    let stored = profile.stored();
    for game in [&effects.state.game, &service.effective().game, &stored.game] {
        assert!(game.recent_games().is_empty());
        assert!(game.remember_boot_source);
        assert!(game.boot_source.is_none());
    }
    assert!(first.exists() && last.exists());
}

fn validated_fixture(
    path: &Path,
    build: lycoris_core::GameBuild,
) -> crate::audio_language::ValidatedAudioSource {
    crate::audio_language::ValidatedAudioSource {
        path: path.canonicalize().unwrap(),
        build,
        language: crate::audio_language::AudioLanguage::from_build(build).unwrap(),
        coverage: crate::audio_language::AudioLanguageCoverage::default(),
    }
}

#[test]
fn accepted_self_alternate_clears_only_audio_ids_and_japanese_font_is_source_scoped() {
    use crate::audio_language::AudioLanguage;
    use lycoris_core::GameBuild;
    use lycoris_render::font_glyphs::MessageFont;
    let profile = Profile::new();
    let usa = source_fixture(&profile, "usa.iso");
    let japan = source_fixture(&profile, "japan.iso");
    let mut stored = SettingsBundle::default();
    stored.app.audio.primary_language = Some(AudioLanguage::English);
    stored.app.audio.alternate_voice_source = Some(japan.parent().unwrap().join("./japan.iso"));
    stored.app.audio.track_devices[0] = Some("recording output".into());
    stored.app.audio.wait_all_voices = true;
    stored.app.audio.volume = 0.35;
    stored.app.message_font.mode = MessageFont::TektonPro;
    stored.app.message_font.path = Some(PathBuf::from("inactive-custom-font.ttf"));
    stored.app.message_font.cell_scale = 4;
    stored.game.aspect_ratio = AspectRatio::Standard4x3;
    profile.write(
        &serde_json::to_vec(&stored.game).unwrap(),
        &stored.app.serialized().unwrap(),
    );
    let mut service = SettingsService::load_from_dir(
        Some(profile.current.clone()),
        SettingsOverrides {
            aspect_ratio: Some(AspectRatio::Wide16x9),
            ..Default::default()
        },
    );
    let opposite = validated_fixture(&japan, GameBuild::Japan);
    assert!(
        service
            .normalize_for_source(&usa, GameBuild::Usa, Some(&opposite))
            .unwrap()
            .is_empty()
    );
    assert_eq!(
        service.effective().app.message_font.mode,
        MessageFont::TektonPro
    );
    let normalized = service
        .normalize_for_source(&japan, GameBuild::Japan, None)
        .unwrap();
    assert_eq!(
        normalized,
        [SettingId::AlternateAudioSource, SettingId::AudioLanguage]
    );
    let mut expected = stored.clone();
    expected.app.audio.primary_language = None;
    expected.app.audio.alternate_voice_source = None;
    assert_eq!(profile.stored(), expected);
    assert_eq!(
        service.effective().app.message_font.mode,
        MessageFont::GameGlyphs
    );
    assert_eq!(
        service.effective().app.audio.primary_language,
        Some(AudioLanguage::Japanese)
    );
    assert_eq!(service.effective().app.audio.alternate_voice_source, None);
    assert!(
        !service
            .pending_restart()
            .contains(&SettingId::AudioLanguage)
    );
    assert!(!service.pending_restart().contains(&SettingId::MessageFont));
    assert_eq!(service.effective().game.aspect_ratio, AspectRatio::Wide16x9);
    let mut session = service.begin_session(SettingsCaller::Application);
    assert_eq!(session.draft.app.message_font.mode, MessageFont::GameGlyphs);
    assert_eq!(session.draft.app.audio.primary_language, None);
    assert!(!session.dirty());
    session.draft.app.audio.mute = true;
    let mut effects = Effects::new(&service);
    service.save(&mut session, &mut effects).unwrap();
    service.promote_pending_with_effects(&mut effects).unwrap();
    assert_eq!(effects.state.app.message_font.mode, MessageFont::GameGlyphs);
    assert_eq!(
        profile.stored().app.message_font.mode,
        MessageFont::TektonPro
    );
    assert_eq!(profile.stored().app.message_font.cell_scale, 4);
    assert!(
        service
            .normalize_for_source(&usa, GameBuild::Usa, None)
            .unwrap()
            .is_empty()
    );
    assert_eq!(
        service.effective().app.message_font.mode,
        MessageFont::TektonPro
    );
    assert_eq!(
        service.effective().app.audio.primary_language,
        Some(AudioLanguage::English)
    );
    assert_eq!(service.configured().app.audio.alternate_voice_source, None);
}

#[test]
fn automatic_language_tracks_both_source_transitions_without_writing_preferences() {
    use crate::audio_language::AudioLanguage;
    use lycoris_core::GameBuild;
    let profile = Profile::new();
    profile.write(b"{}", b"audio_volume = 0.45\n");
    let usa = source_fixture(&profile, "usa.iso");
    let japan = source_fixture(&profile, "japan.iso");
    let mut service = profile.service();
    for (path, build, language) in [
        (&usa, GameBuild::Usa, AudioLanguage::English),
        (&japan, GameBuild::Japan, AudioLanguage::Japanese),
        (&usa, GameBuild::Usa, AudioLanguage::English),
    ] {
        assert!(
            service
                .normalize_for_source(path, build, None)
                .unwrap()
                .is_empty()
        );
        assert_eq!(
            service.effective().app.audio.primary_language,
            Some(language)
        );
        assert_eq!(service.configured().app.audio.primary_language, None);
        assert!(
            !service
                .pending_restart()
                .contains(&SettingId::AudioLanguage)
        );
        assert!(!service.begin_session(SettingsCaller::Application).dirty());
    }
    assert_eq!(fs::read(profile.current.join(GAME_FILE)).unwrap(), b"{}");
    assert_eq!(
        fs::read(profile.current.join(APP_FILE)).unwrap(),
        b"audio_volume = 0.45\n"
    );
}

#[test]
fn failed_source_normalization_retains_old_context_and_recovery_journal() {
    use lycoris_core::GameBuild;
    let profile = Profile::new();
    let usa = source_fixture(&profile, "usa.iso");
    let japan = source_fixture(&profile, "japan.iso");
    let mut stored = SettingsBundle::default();
    stored.app.audio.alternate_voice_source = Some(japan.clone());
    profile.write(
        &serde_json::to_vec(&stored.game).unwrap(),
        &stored.app.serialized().unwrap(),
    );
    let mut service = profile.service();
    service
        .normalize_for_source(
            &usa,
            GameBuild::Usa,
            Some(&validated_fixture(&japan, GameBuild::Japan)),
        )
        .unwrap();
    let opening = service.effective().clone();
    fs::create_dir(profile.current.join(TRANSACTION_DIR)).unwrap();
    fs::write(
        profile.current.join(TRANSACTION_DIR).join("manifest.json"),
        b"damaged journal",
    )
    .unwrap();
    let error = service
        .normalize_for_source(&japan, GameBuild::Japan, None)
        .unwrap_err();
    assert!(!error.configured_is_known);
    assert_eq!(service.effective(), &opening);
    assert!(service.source_matches(&usa, GameBuild::Usa));
    assert!(!service.source_matches(&japan, GameBuild::Japan));
    assert!(
        profile
            .current
            .join(TRANSACTION_DIR)
            .join("manifest.json")
            .is_file()
    );
}

#[test]
fn absent_audio_output_falls_back_but_explicit_null_has_priority() {
    let profile = Profile::new();
    profile.write(b"{}", b"audio_device = Saved speakers\n");
    let absent = profile.service();
    assert_eq!(
        absent.persisted().game.audio_device.as_deref(),
        Some("Saved speakers")
    );
    assert_eq!(
        absent.persisted().app.audio.device.as_deref(),
        Some("Saved speakers")
    );
    profile.write(
        br#"{"audio_device":null}"#,
        b"audio_device = Saved speakers\n",
    );
    let explicit = profile.service();
    assert_eq!(explicit.persisted().game.audio_device, None);
    assert_eq!(explicit.persisted().app.audio.device, None);
    let viewer = AppSettings::load_from_dir(Some(profile.current.clone()));
    assert_eq!(viewer.audio.device, None);
    profile.write(
        br#"{"audio_device":"Game speakers"}"#,
        b"audio_device = Viewer speakers\n",
    );
    assert_eq!(
        profile.service().persisted().app.audio.device.as_deref(),
        Some("Game speakers")
    );
}

#[test]
fn loading_without_stores_creates_nothing_until_the_first_save() {
    let profile = Profile::new();
    let mut service = profile.service();
    assert!(!profile.current.exists());
    let mut session = service.begin_session(SettingsCaller::Startup);
    session.draft.app.audio.mute = true;
    let mut effects = Effects::new(&service);
    service.save(&mut session, &mut effects).unwrap();
    assert!(profile.current.join(GAME_FILE).is_file());
    assert!(profile.current.join(APP_FILE).is_file());
}

#[test]
fn unrelated_saves_preserve_stored_choices_under_cli_overrides() {
    let profile = Profile::new();
    profile.write(
        br#"{"aspect_ratio":"Standard4x3"}"#,
        b"depth_of_field = off\n",
    );
    let mut service = SettingsService::load_from_dir(
        Some(profile.current.clone()),
        SettingsOverrides {
            aspect_ratio: Some(AspectRatio::Wide16x9),
            depth_of_field: Some(DepthOfFieldSetting::On),
            ..SettingsOverrides::default()
        },
    );
    assert_eq!(service.effective().game.aspect_ratio, AspectRatio::Wide16x9);
    assert_eq!(
        service.persisted().game.aspect_ratio,
        AspectRatio::Standard4x3
    );
    let mut session = service.begin_session(SettingsCaller::Application);
    session.draft.app.audio.volume = 0.5;
    session.mark_edited(SettingId::AudioVolume);
    let mut effects = Effects::new(&service);
    service.save(&mut session, &mut effects).unwrap();
    let stored = profile.stored();
    assert_eq!(stored.game.aspect_ratio, AspectRatio::Standard4x3);
    assert_eq!(stored.app.depth_of_field, DepthOfFieldSetting::Off);
    assert_eq!(service.effective().game.aspect_ratio, AspectRatio::Wide16x9);
    assert_eq!(
        service.effective().app.depth_of_field,
        DepthOfFieldSetting::On
    );
    let mut second = service.begin_session(SettingsCaller::Application);
    second.mark_edited(SettingId::AspectRatio);
    assert!(
        second.dirty(),
        "explicitly choosing the override is a new preference"
    );
    service.save(&mut second, &mut effects).unwrap();
    assert_eq!(profile.stored().game.aspect_ratio, AspectRatio::Wide16x9);
}

#[test]
fn old_settings_file_with_retired_accuracy_line_still_loads() {
    let profile = Profile::new();
    profile.write(
        br#"{"aspect_ratio":"Standard4x3"}"#,
        b"audio_volume = 0.35\naccuracy_preview = off\npreload_trigger_map = off\n",
    );
    let mut service = profile.service();
    assert!(service.status.is_empty(), "{}", service.status);
    assert!(service.persisted_is_known);
    assert_eq!(
        service.persisted().game.aspect_ratio,
        AspectRatio::Standard4x3
    );
    assert_eq!(service.persisted().app.audio.volume, 0.35);
    let viewer = AppSettings::load_from_dir(Some(profile.current.clone()));
    assert_eq!(viewer.audio.volume, 0.35);
    let mut session = service.begin_session(SettingsCaller::Application);
    session.draft.app.audio.volume = 0.5;
    session.mark_edited(SettingId::AudioVolume);
    let mut effects = Effects::new(&service);
    service.save(&mut session, &mut effects).unwrap();
    let saved = fs::read_to_string(profile.current.join(APP_FILE)).unwrap();
    assert!(!saved.contains("accuracy_preview"), "{saved}");
    assert!(!saved.contains("preload_trigger_map"), "{saved}");
    assert_eq!(profile.stored().app.audio.volume, 0.5);
}

#[test]
fn discard_rolls_back_screen_audio_controller_and_bindings() {
    let mut service = SettingsService::from_settings(
        GameSettings::default(),
        AppSettings::default(),
        SettingsOverrides::default(),
    );
    let original = service.effective().clone();
    let mut session = service.begin_session(SettingsCaller::Camp);
    session.draft.game.aspect_ratio = AspectRatio::Standard4x3;
    session.draft.game.fullscreen = true;
    session.draft.game.selected_device = Some("disconnected-controller".into());
    session.draft.game.keyboard_mode = ControlsMode::Advanced;
    session.draft.app.audio.mute = true;
    session.draft.app.audio.volume = 0.2;
    let mut effects = Effects::new(&service);
    service.preview(&mut session, &mut effects).unwrap();
    assert_ne!(effects.state, original);
    service.discard(&mut session, &mut effects).unwrap();
    assert_eq!(effects.state, original);
    assert_eq!(service.effective(), &original);
    assert!(!session.dirty());
}

#[test]
fn display_keep_then_edit_revert_restores_last_kept_draft_and_effective_state() {
    let mut service = SettingsService::from_settings(
        GameSettings::default(),
        AppSettings::default(),
        SettingsOverrides::default(),
    );
    let mut session = service.begin_session(SettingsCaller::Application);
    let mut effects = Effects::new(&service);
    session.draft.game.fullscreen = true;
    session.mark_edited(SettingId::Fullscreen);
    service
        .preview_display(&mut session, Duration::from_secs(10), &mut effects)
        .unwrap();
    session.confirm_display();
    session.draft.game.fullscreen = false;
    session.mark_edited(SettingId::Fullscreen);
    service
        .preview_display(&mut session, Duration::from_secs(10), &mut effects)
        .unwrap();
    service.revert_display(&mut session, &mut effects).unwrap();
    assert!(session.draft.game.fullscreen);
    assert!(service.effective().game.fullscreen);
    assert_eq!(session.draft.game.aspect_ratio, AspectRatio::Wide16x9);
    assert_eq!(effects.state.game.aspect_ratio, AspectRatio::Wide16x9);
    assert!(session.edited_ids().contains(&SettingId::Fullscreen));
    assert!(!session.edited_ids().contains(&SettingId::AspectRatio));
}

#[test]
fn new_game_end_and_back_outcomes_survive_dirty_confirmation() {
    let service = SettingsService::from_settings(
        GameSettings::default(),
        AppSettings::default(),
        SettingsOverrides::default(),
    );
    let mut clean = service.begin_session(SettingsCaller::NewGame);
    assert_eq!(
        clean.request_close(CloseIntent::End),
        CloseRequest::Finish(SettingsOutcome::StartNewGame)
    );
    assert_eq!(
        clean.request_close(CloseIntent::Back),
        CloseRequest::Finish(SettingsOutcome::ReturnToTitle)
    );
    let mut dirty = service.begin_session(SettingsCaller::NewGame);
    dirty.draft.app.audio.mute = true;
    assert_eq!(
        dirty.request_close(CloseIntent::End),
        CloseRequest::Save(SettingsOutcome::StartNewGame)
    );
    // Back keeps the edits like End: r_InitialSetting applies each choice
    // on Confirm and reverts nothing.
    assert_eq!(
        dirty.request_close(CloseIntent::Back),
        CloseRequest::Save(SettingsOutcome::ReturnToTitle)
    );
    assert!(!dirty.needs_close_confirmation());
    assert_eq!(
        dirty.requested_outcome(),
        Some(SettingsOutcome::ReturnToTitle)
    );
    dirty.set_blocking_operation(Some("Resolve the binding conflict first.".into()));
    assert!(matches!(
        dirty.request_close(CloseIntent::End),
        CloseRequest::Blocked(_)
    ));
    for caller in [
        SettingsCaller::Camp,
        SettingsCaller::Application,
        SettingsCaller::Startup,
    ] {
        let mut session = service.begin_session(caller);
        assert_eq!(
            session.request_close(CloseIntent::End),
            CloseRequest::Finish(SettingsOutcome::ReturnToCaller)
        );
        assert_eq!(
            session.request_close(CloseIntent::Back),
            CloseRequest::Finish(SettingsOutcome::ReturnToCaller)
        );
    }
}

#[test]
fn effect_failure_restores_exact_both_stores_and_effective_snapshot() {
    let profile = Profile::new();
    let old_game = br#"{"aspect_ratio":"Standard4x3","audio_device":null}"#;
    let old_app = b"# retain exact prior bytes on failure\naudio_volume = 0.8\n";
    profile.write(old_game, old_app);
    let mut service = profile.service();
    let original = service.effective().clone();
    let mut session = service.begin_session(SettingsCaller::NewGame);
    session.draft.game.fullscreen = true;
    session.draft.app.audio.volume = 0.3;
    let mut effects = Effects::new(&service);
    effects.fail_apply = true;
    assert!(service.save(&mut session, &mut effects).is_err());
    assert_eq!(fs::read(profile.current.join(GAME_FILE)).unwrap(), old_game);
    assert_eq!(fs::read(profile.current.join(APP_FILE)).unwrap(), old_app);
    assert_eq!(effects.state, original);
    assert_eq!(service.effective(), &original);
    assert!(session.dirty());
    assert!(session.error.contains("synthetic apply refusal"));
    assert!(!profile.current.join(TRANSACTION_DIR).exists());
}

#[test]
fn incomplete_replacement_recovers_both_original_stores_on_next_load() {
    let profile = Profile::new();
    profile.write(b"{}", b"audio_volume = 0.7\n");
    let mut changed = profile.stored();
    changed.game.fullscreen = true;
    changed.app.audio.volume = 0.2;
    let transaction = Transaction::stage(&profile.current, &changed).unwrap();
    checked_install(
        &transaction.root().join("new-0"),
        &profile.current.join(GAME_FILE),
        &transaction.manifest.new_sha256[0],
        &transaction.root().join("install-0"),
    )
    .unwrap();
    assert_ne!(fs::read(profile.current.join(GAME_FILE)).unwrap(), b"{}");
    drop(transaction); // process interruption: no normal rollback or commit
    let recovered = profile.service();
    assert!(!recovered.persisted().game.fullscreen);
    assert_eq!(recovered.persisted().app.audio.volume, 0.7);
    assert_eq!(fs::read(profile.current.join(GAME_FILE)).unwrap(), b"{}");
    assert_eq!(
        fs::read(profile.current.join(APP_FILE)).unwrap(),
        b"audio_volume = 0.7\n"
    );
    assert!(!profile.current.join(TRANSACTION_DIR).exists());
}

#[test]
fn interrupted_first_save_removes_the_new_stores() {
    let profile = Profile::new();
    let mut changed = profile.stored();
    fs::create_dir(&profile.current).unwrap();
    changed.game.fullscreen = true;
    let transaction = Transaction::stage(&profile.current, &changed).unwrap();
    transaction.install().unwrap();
    drop(transaction);
    let recovered = profile.service();
    assert!(!recovered.persisted().game.fullscreen);
    assert!(!profile.current.join(GAME_FILE).exists());
    assert!(!profile.current.join(APP_FILE).exists());
}

#[test]
fn durable_commit_marker_keeps_both_new_values_after_interrupted_cleanup() {
    let profile = Profile::new();
    profile.write(b"{}", b"");
    let mut changed = profile.stored();
    changed.game.fullscreen = true;
    changed.app.audio.volume = 0.2;
    let transaction = Transaction::stage(&profile.current, &changed).unwrap();
    transaction.install().unwrap();
    write_synced(&transaction.root().join("committed"), COMMIT_MARKER).unwrap();
    drop(transaction);
    let recovered = profile.service();
    assert!(recovered.persisted().game.fullscreen);
    assert_eq!(recovered.persisted().app.audio.volume, 0.2);
    assert!(!profile.current.join(TRANSACTION_DIR).exists());
}

#[test]
fn rollback_failure_retains_recovery_information_and_reports_known_effective_state() {
    let profile = Profile::new();
    profile.write(b"{}", b"");
    let mut service = profile.service();
    let original = service.effective().clone();
    let mut session = service.begin_session(SettingsCaller::Application);
    session.draft.game.fullscreen = true;
    let mut effects = Effects::new(&service);
    effects.fail_apply = true;
    effects.corrupt_backup = Some(profile.current.join(TRANSACTION_DIR).join("old-0"));
    let error = service.save(&mut session, &mut effects).unwrap_err();
    assert!(error.recovery_error.is_some());
    assert!(
        profile
            .current
            .join(TRANSACTION_DIR)
            .join("manifest.json")
            .is_file()
    );
    assert!(!service.persisted_is_known);
    assert!(service.effective_is_known);
    assert_eq!(effects.state, original);
    assert!(session.dirty());
    assert!(recover_preferences(&profile.current).is_err());
    assert!(service.discard(&mut session, &mut effects).is_err());
    assert!(
        session.dirty(),
        "unrecovered persistence must not silently close on Discard"
    );
    assert!(service.effective_is_known);
}

#[test]
fn save_retry_keeps_persistence_unknown_until_the_existing_journal_recovers() {
    let profile = Profile::new();
    profile.write(b"{}", b"");
    let mut service = profile.service();
    let original = service.effective().clone();
    let mut session = service.begin_session(SettingsCaller::Application);
    session.draft.app.audio.mute = true;
    let mut effects = Effects::new(&service);
    effects.fail_apply = true;
    effects.corrupt_backup = Some(profile.current.join(TRANSACTION_DIR).join("old-0"));
    service.save(&mut session, &mut effects).unwrap_err();
    assert!(!service.persisted_is_known);
    let installed_game = fs::read(profile.current.join(GAME_FILE)).unwrap();
    let installed_app = fs::read(profile.current.join(APP_FILE)).unwrap();

    effects.fail_apply = false;
    let error = service.save(&mut session, &mut effects).unwrap_err();
    assert!(!error.configured_is_known);
    assert!(error.effective_is_known);
    assert!(error.recovery_error.is_some());
    assert!(!service.persisted_is_known);
    assert!(service.effective_is_known);
    assert_eq!(effects.state, original);
    assert!(session.dirty());
    assert!(
        profile
            .current
            .join(TRANSACTION_DIR)
            .join("manifest.json")
            .is_file()
    );
    assert_eq!(
        fs::read(profile.current.join(GAME_FILE)).unwrap(),
        installed_game
    );
    assert_eq!(
        fs::read(profile.current.join(APP_FILE)).unwrap(),
        installed_app
    );

    // Recover the original backup, then retry the same kept draft.
    fs::write(profile.current.join(TRANSACTION_DIR).join("old-0"), b"{}").unwrap();
    service.save(&mut session, &mut effects).unwrap();
    assert!(service.persisted_is_known);
    assert!(service.effective_is_known);
    assert!(profile.stored().app.audio.mute);
    assert!(!profile.current.join(TRANSACTION_DIR).exists());
}

#[test]
fn lock_failure_cannot_promote_an_unrecovered_store_to_known() {
    let profile = Profile::new();
    profile.write(b"{}", b"");
    let journal = profile.current.join(TRANSACTION_DIR);
    fs::create_dir(&journal).unwrap();
    fs::write(journal.join("manifest.json"), b"invalid journal").unwrap();
    let mut service = profile.service();
    assert!(!service.persisted_is_known);
    let lock = profile.current.join(".settings-write.lock");
    fs::remove_file(&lock).unwrap();
    fs::create_dir(&lock).unwrap();
    let mut session = service.begin_session(SettingsCaller::Application);
    session.draft.app.audio.mute = true;
    let mut effects = Effects::new(&service);
    let error = service.save(&mut session, &mut effects).unwrap_err();
    assert!(!error.configured_is_known);
    assert!(!service.persisted_is_known);
    let error = service.discard(&mut session, &mut effects).unwrap_err();
    assert!(!error.configured_is_known);
    assert!(!service.persisted_is_known);
    assert!(session.dirty());
    assert!(journal.join("manifest.json").is_file());
    assert_eq!(fs::read(profile.current.join(GAME_FILE)).unwrap(), b"{}");
    assert_eq!(fs::read(profile.current.join(APP_FILE)).unwrap(), b"");
}

#[test]
fn stale_viewer_write_merges_changed_fields_and_mirrors_explicit_output_clear() {
    let profile = Profile::new();
    profile.write(b"{}", b"audio_volume = 0.8\n");
    let mut stale = AppSettings::load_from_dir(Some(profile.current.clone()));
    let mut service = profile.service();
    let mut session = service.begin_session(SettingsCaller::Application);
    session.draft.app.audio.device = Some("Chosen speakers".into());
    session.mark_edited(SettingId::AudioOutput);
    session.draft.app.audio.primary_language = Some(crate::audio_language::AudioLanguage::Japanese);
    session.draft.app.audio.alternate_voice_source = Some(PathBuf::from("alternate-game.iso"));
    let mut effects = Effects::new(&service);
    service.save(&mut session, &mut effects).unwrap();
    stale.audio.mute = true;
    stale.save();
    let merged = profile.stored();
    assert!(merged.app.audio.mute);
    assert_eq!(merged.game.audio_device.as_deref(), Some("Chosen speakers"));
    assert_eq!(
        merged.app.audio.primary_language,
        Some(crate::audio_language::AudioLanguage::Japanese)
    );
    assert_eq!(
        merged.app.audio.alternate_voice_source,
        Some(PathBuf::from("alternate-game.iso"))
    );
    stale.audio.device = None;
    stale.save();
    assert_eq!(profile.stored().game.audio_device, None);
    assert_eq!(profile.stored().app.audio.device, None);
}

#[test]
fn invalid_draft_never_stages_or_changes_existing_files() {
    let profile = Profile::new();
    profile.write(b"{}", b"audio_volume = 0.8\n");
    let mut service = profile.service();
    let mut session = service.begin_session(SettingsCaller::NewGame);
    session.draft.app.audio.device = Some("speakers\naudio_volume = 0".into());
    session.mark_edited(SettingId::AudioOutput);
    let mut effects = Effects::new(&service);
    assert!(service.save(&mut session, &mut effects).is_err());
    assert_eq!(fs::read(profile.current.join(GAME_FILE)).unwrap(), b"{}");
    assert_eq!(
        fs::read(profile.current.join(APP_FILE)).unwrap(),
        b"audio_volume = 0.8\n"
    );
    assert!(!profile.current.join(TRANSACTION_DIR).exists());
    assert!(session.dirty());
}

#[test]
fn concurrent_owned_game_changes_serialize_and_merge() {
    let profile = Profile::new();
    profile.write(b"{}", b"");
    let baseline = profile.stored().game;
    let barrier = std::sync::Arc::new(std::sync::Barrier::new(2));
    let mut workers = Vec::new();
    for index in 0..2 {
        let dir = profile.current.clone();
        let baseline = baseline.clone();
        let barrier = barrier.clone();
        workers.push(std::thread::spawn(move || {
            let mut changed = baseline.clone();
            if index == 0 {
                changed.fullscreen = true;
            } else {
                changed.aspect_ratio = AspectRatio::Standard4x3;
            }
            barrier.wait();
            save_game_changes_in(Some(&baseline), &changed, &dir).unwrap();
        }));
    }
    for worker in workers {
        worker.join().unwrap();
    }
    let stored = profile.stored();
    assert!(stored.game.fullscreen);
    assert_eq!(stored.game.aspect_ratio, AspectRatio::Standard4x3);
}

#[test]
fn next_session_promotion_applies_deferred_preferences_and_preserves_cli_choices() {
    let profile = Profile::new();
    profile.write(br#"{"aspect_ratio":"Standard4x3"}"#, b"");
    let mut service = SettingsService::load_from_dir(
        Some(profile.current.clone()),
        SettingsOverrides {
            aspect_ratio: Some(AspectRatio::Wide16x9),
            ..SettingsOverrides::default()
        },
    );
    let mut session = service.begin_session(SettingsCaller::NewGame);
    session.draft.app.audio.primary_language = Some(crate::audio_language::AudioLanguage::Japanese);
    session.draft.app.audio.device = Some("live-output".into());
    session.mark_edited(SettingId::AudioOutput);
    session.draft.app.audio.track_devices[1] = Some("next-session-output".into());
    session.mark_edited(SettingId::RecordingTracks);
    let mut effects = Effects::new(&service);
    service.save(&mut session, &mut effects).unwrap();
    // Audio Language and the output device apply live; a recording track's
    // device waits for the next session.
    assert_eq!(
        effects.state.app.audio.primary_language,
        Some(crate::audio_language::AudioLanguage::Japanese)
    );
    assert_eq!(
        effects.state.app.audio.device.as_deref(),
        Some("live-output")
    );
    assert_eq!(service.pending_restart(), vec![SettingId::RecordingTracks]);
    service.promote_pending_with_effects(&mut effects).unwrap();
    assert_eq!(
        effects.state.app.audio.primary_language,
        Some(crate::audio_language::AudioLanguage::Japanese)
    );
    assert_eq!(
        effects.state.app.audio.track_devices[1].as_deref(),
        Some("next-session-output")
    );
    assert_eq!(effects.state.game.aspect_ratio, AspectRatio::Wide16x9);
    assert!(service.pending_restart().is_empty());
}

/// The recording tracks' devices copy apart from Wait for All Voices and,
/// like it, wait for the next session.
#[test]
fn recording_tracks_are_a_deferred_recording_preference() {
    let id = SettingId::RecordingTracks;
    assert_eq!(id.stable_id(), "application.recording_tracks");
    assert_eq!(id.tab(), SettingId::WaitAllVoices.tab());
    assert!(SettingId::ALL.contains(&id));
    let mut source = SettingsBundle::default();
    source.app.audio.track_devices[2] = Some("CABLE-C".into());
    source.app.audio.wait_all_voices = true;
    let mut target = SettingsBundle::default();
    copy_setting(id, &source, &mut target);
    assert_eq!(
        target.app.audio.track_devices[2].as_deref(),
        Some("CABLE-C")
    );
    assert!(!target.app.audio.wait_all_voices);
    assert_eq!(
        changed_app_ids(&AppSettings::default(), &target.app),
        BTreeSet::from([id])
    );

    let mut service = SettingsService::from_settings(
        GameSettings::default(),
        AppSettings::default(),
        SettingsOverrides::default(),
    );
    assert_eq!(
        service.capability(id),
        service.capability(SettingId::WaitAllVoices)
    );
    assert_eq!(service.capability(id).support, SettingSupport::NextBoot);
    let mut session = service.begin_session(SettingsCaller::Application);
    session.draft.app.audio.track_devices[0] = Some("CABLE-A".into());
    session.mark_edited(id);
    let mut effects = Effects::new(&service);
    service.save(&mut session, &mut effects).unwrap();
    assert!(service.persisted().app.audio.recording_tracks_on());
    assert!(!effects.state.app.audio.recording_tracks_on());
    assert_eq!(service.pending_restart(), vec![id]);
    service.promote_pending_with_effects(&mut effects).unwrap();
    assert!(effects.state.app.audio.recording_tracks_on());
    assert!(service.pending_restart().is_empty());
}

#[test]
fn corrupt_preferences_use_defaults_with_an_explicit_status() {
    let profile = Profile::new();
    profile.write(b"not json", b"\xff\xfe");
    let service = profile.service();
    assert_eq!(service.persisted().game, GameSettings::default());
    assert_eq!(service.persisted().app, AppSettings::default());
    assert!(service.status.contains("Game settings unreadable"));
    assert!(service.status.contains("Application settings unreadable"));
    assert_eq!(
        fs::read(profile.current.join(GAME_FILE)).unwrap(),
        b"not json"
    );
    assert_eq!(
        fs::read(profile.current.join(APP_FILE)).unwrap(),
        b"\xff\xfe"
    );
}

#[test]
fn native_battle_camera_change_survives_host_save_and_discard_keeps_the_original() {
    let mut service = SettingsService::from_settings(
        GameSettings::default(),
        AppSettings::default(),
        SettingsOverrides::default(),
    );
    service.set_capability(SettingId::BattleCamera, SettingCapability::live());
    service.set_capability(SettingId::Vibration, SettingCapability::live());
    let mut effects = Effects::new(&service);
    let mut session = service.begin_session(SettingsCaller::Camp);
    session.bind_native_battle_camera(0);
    session.bind_native_vibration(false);
    session.draft.game.battle_camera_homing = true;
    session.mark_edited(SettingId::BattleCamera);
    session.draft.game.vibration = true;
    session.mark_edited(SettingId::Vibration);
    assert!(matches!(
        session.request_close(CloseIntent::Back),
        CloseRequest::Save(_)
    ));
    service.save(&mut session, &mut effects).unwrap();
    assert!(!session.dirty());
    assert!(
        session.native_battle_camera_changed(),
        "native completion follows host save"
    );
    assert!(
        session.native_vibration_changed(),
        "a saved vibration edit still reaches the Camp completion"
    );
    session.bind_native_battle_camera_epoch(19);
    assert_eq!(session.native_battle_camera_epoch(), Some(19));
    session.acknowledge_native_battle_camera();
    assert!(
        !session.native_battle_camera_changed(),
        "accepted close must not queue the same edit twice"
    );
    let json = serde_json::to_value(&session.draft.game).unwrap();
    assert!(
        json.get("battle_camera_homing").is_none(),
        "normal game saves own this option"
    );

    let mut session = service.begin_session(SettingsCaller::Camp);
    session.bind_native_battle_camera(3);
    assert!(session.draft.game.battle_camera_homing);
    assert!(
        !session.native_battle_camera_changed(),
        "an existing native mode is untouched until edited"
    );
    session.bind_native_vibration(true);
    session.draft.game.battle_camera_homing = false;
    session.mark_edited(SettingId::BattleCamera);
    session.draft.game.vibration = false;
    session.mark_edited(SettingId::Vibration);
    service.discard(&mut session, &mut effects).unwrap();
    assert!(session.draft.game.battle_camera_homing);
    assert!(!session.native_battle_camera_changed());
    assert!(
        !session.native_vibration_changed(),
        "a discarded edit is not sent"
    );
}
