use super::*;
use crate::game_settings::ControlsMode;
use std::sync::atomic::{AtomicU64, Ordering};

struct Profile {
    root: PathBuf,
    fixture_root: PathBuf,
    current: PathBuf,
    legacy: PathBuf,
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
            current: root.join("Lycoris Tales"),
            legacy: root.join("lycoris-tales"),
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

fn attached_controller_fixture() -> ControllerDeviceView {
    ControllerDeviceView {
        id: "xinput:0".into(),
        name: "XInput Controller 1".into(),
        kind: lycoris_input_windows::DeviceKind::Xbox,
        vendor_id: None,
        product_id: None,
        connected: false,
        buttons: vec![false; 10],
        axes: vec![0.0; 6],
        hats: vec![None],
        available_buttons: (0..10).collect(),
        available_axes: (0..6).collect(),
        available_hats: vec![],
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
    stored.app.audio.voice_source_2 = Some(PathBuf::from("recording.iso"));
    stored.app.audio.device_2 = Some("recording output".into());
    stored.app.audio.dual_voice_wait = true;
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
fn detaching_japanese_source_restores_future_font_choice_without_forgetting_last_region() {
    use crate::audio_language::AudioLanguage;
    use lycoris_core::GameBuild;
    use lycoris_render::font_glyphs::MessageFont;
    let profile = Profile::new();
    let japan = source_fixture(&profile, "japan.iso");
    let usa = source_fixture(&profile, "usa.iso");
    profile.write(
        b"{}",
        b"message_font = tekton\naudio_primary_language = japanese\n",
    );
    let mut service = profile.service();
    service
        .normalize_for_source(&japan, GameBuild::Japan, None)
        .unwrap();
    assert_eq!(
        service.effective().app.message_font.mode,
        MessageFont::GameGlyphs
    );
    service.detach_source();
    assert!(!service.source_matches(&japan, GameBuild::Japan));
    assert_eq!(
        service
            .begin_session(SettingsCaller::Startup)
            .draft
            .app
            .message_font
            .mode,
        service.persisted().app.message_font.mode
    );
    assert_eq!(
        service
            .normalize_for_source(&usa, GameBuild::Usa, None)
            .unwrap(),
        [SettingId::AudioLanguage]
    );
    assert_eq!(service.configured().app.audio.primary_language, None);
    assert_eq!(
        service.effective().app.audio.primary_language,
        Some(AudioLanguage::English)
    );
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
fn source_switch_without_valid_opposite_resets_language_but_same_source_boot_retains_fallback() {
    use crate::audio_language::AudioLanguage;
    use lycoris_core::GameBuild;
    let profile = Profile::new();
    profile.write(
        b"{}",
        b"audio_primary_language = japanese\naudio_alternate_voice_source = missing-japan.iso\n",
    );
    let usa = source_fixture(&profile, "usa.iso");
    let japan = source_fixture(&profile, "japan.iso");
    let mut service = profile.service();
    for _ in 0..2 {
        assert!(
            service
                .normalize_for_source(&usa, GameBuild::Usa, None)
                .unwrap()
                .is_empty()
        );
        assert_eq!(
            service.configured().app.audio.primary_language,
            Some(AudioLanguage::Japanese)
        );
        assert_eq!(
            service.effective().app.audio.primary_language,
            Some(AudioLanguage::English)
        );
        assert!(
            service
                .pending_restart()
                .contains(&SettingId::AudioLanguage)
        );
    }
    assert_eq!(
        service
            .normalize_for_source(&japan, GameBuild::Japan, None)
            .unwrap(),
        [SettingId::AudioLanguage]
    );
    assert_eq!(profile.stored().app.audio.primary_language, None);
    assert_eq!(
        profile.stored().app.audio.alternate_voice_source.as_deref(),
        Some(Path::new("missing-japan.iso"))
    );
    assert_eq!(
        service.effective().app.audio.primary_language,
        Some(AudioLanguage::Japanese)
    );
    assert!(
        !service
            .pending_restart()
            .contains(&SettingId::AudioLanguage)
    );
}

#[test]
fn distinct_verified_opposite_source_preserves_explicit_route_across_source_change() {
    use crate::audio_language::AudioLanguage;
    use lycoris_core::GameBuild;
    let profile = Profile::new();
    let usa = source_fixture(&profile, "usa.iso");
    let japan = source_fixture(&profile, "japan.iso");
    let other_usa = source_fixture(&profile, "other-usa.iso");
    profile.write(b"{}", b"");
    let mut service = profile.service();
    service
        .normalize_for_source(&usa, GameBuild::Usa, None)
        .unwrap();
    let mut session = service.begin_session(SettingsCaller::Application);
    session.draft.app.audio.primary_language = Some(AudioLanguage::English);
    session.draft.app.audio.alternate_voice_source = Some(other_usa.clone());
    let mut effects = Effects::new(&service);
    service.save(&mut session, &mut effects).unwrap();
    let opposite = validated_fixture(&other_usa, GameBuild::Usa);
    assert!(
        service
            .normalize_for_source(&japan, GameBuild::Japan, Some(&opposite))
            .unwrap()
            .is_empty()
    );
    assert_eq!(
        service.configured().app.audio.primary_language,
        Some(AudioLanguage::English)
    );
    assert_eq!(
        service.configured().app.audio.alternate_voice_source,
        Some(other_usa)
    );
    assert_eq!(
        service.effective().app.audio.primary_language,
        Some(AudioLanguage::Japanese)
    );
    service.promote_pending_with_effects(&mut effects).unwrap();
    service.set_effective_primary_language(Some(AudioLanguage::English));
    assert!(
        !service
            .pending_restart()
            .contains(&SettingId::AudioLanguage)
    );
    assert_eq!(
        service.effective().app.audio.primary_language,
        Some(AudioLanguage::English)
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
fn replaced_source_at_the_same_path_uses_the_new_region() {
    use crate::audio_language::AudioLanguage;
    use lycoris_core::GameBuild;
    let profile = Profile::new();
    let path = source_fixture(&profile, "game.iso");
    profile.write(
        b"{}",
        b"audio_primary_language = english\nmessage_font = tekton-pro\n",
    );
    let mut service = profile.service();
    service
        .normalize_for_source(&path, GameBuild::Usa, None)
        .unwrap();
    assert!(!service.source_matches(&path, GameBuild::Japan));
    assert_eq!(
        service
            .normalize_for_source(&path, GameBuild::Japan, None)
            .unwrap(),
        [SettingId::AudioLanguage]
    );
    assert_eq!(service.configured().app.audio.primary_language, None);
    assert_eq!(
        service.effective().app.audio.primary_language,
        Some(AudioLanguage::Japanese)
    );
    assert_eq!(
        service.effective().app.message_font.mode,
        lycoris_render::font_glyphs::MessageFont::GameGlyphs
    );
}

#[test]
fn late_discovery_initializes_fresh_open_menu_without_owning_unrelated_edits() {
    let profile = Profile::new();
    let mut service = profile.service();
    let device = attached_controller_fixture();
    let mut session = service.begin_session(SettingsCaller::Startup);
    session.draft.app.audio.volume = 0.2;
    session.mark_edited(SettingId::AudioVolume);
    assert!(
        service
            .initialize_connected_controller_in_session(&mut session, std::slice::from_ref(&device))
            .unwrap()
    );
    assert!(session.draft.game.controls_initialized);
    assert_eq!(
        session.draft.game.selected_device.as_deref(),
        Some("xinput:0")
    );
    assert_eq!(session.draft.game.controls_mode(), ControlsMode::Simple);
    assert_eq!(session.edited_ids(), [SettingId::AudioVolume]);
    assert_eq!(session.draft.app.audio.volume, 0.2);
    assert_eq!(service.persisted().app.audio.volume, 1.0);
    assert!(profile.stored().game.controls_initialized);
    let mut effects = Effects::new(&service);
    service.discard(&mut session, &mut effects).unwrap();
    assert!(!session.dirty());
    assert_eq!(
        session.draft.game.selected_device.as_deref(),
        Some("xinput:0")
    );
    assert_eq!(
        effects.state.game.selected_device.as_deref(),
        Some("xinput:0")
    );
}

#[test]
fn controller_initialization_respects_open_custom_edits_and_latest_explicit_none() {
    let profile = Profile::new();
    let mut stale = profile.service();
    let device = attached_controller_fixture();
    let mut session = stale.begin_session(SettingsCaller::Startup);
    session.mark_edited(SettingId::ControllerDevice);
    assert!(
        !stale
            .initialize_connected_controller_in_session(&mut session, std::slice::from_ref(&device))
            .unwrap()
    );
    assert!(!profile.current.exists());
    let mut newer = profile.service();
    let mut edit = newer.begin_session(SettingsCaller::Startup);
    edit.draft.game.controls_initialized = true;
    edit.mark_edited(SettingId::ControllerDevice);
    let mut effects = Effects::new(&newer);
    newer.save(&mut edit, &mut effects).unwrap();
    let before = fs::read(profile.current.join(GAME_FILE)).unwrap();
    assert!(
        stale
            .initialize_connected_controller(std::slice::from_ref(&device))
            .unwrap()
    );
    assert!(stale.effective().game.controls_initialized);
    assert_eq!(stale.effective().game.selected_device, None);
    assert!(stale.effective().game.profiles.is_empty());
    assert_eq!(fs::read(profile.current.join(GAME_FILE)).unwrap(), before);
}

#[test]
fn fullscreen_revert_keeps_an_already_previewed_aspect_edit_and_its_ownership() {
    let profile = Profile::new();
    profile.write(b"{}", b"");
    let mut service = profile.service();
    let mut session = service.begin_session(SettingsCaller::Application);
    let mut effects = Effects::new(&service);
    session.draft.game.aspect_ratio = AspectRatio::Standard4x3;
    session.mark_edited(SettingId::AspectRatio);
    service.preview(&mut session, &mut effects).unwrap();
    assert!(session.display_confirmation().is_none());
    session.draft.game.fullscreen = true;
    session.mark_edited(SettingId::Fullscreen);
    service
        .preview_display(&mut session, Duration::ZERO, &mut effects)
        .unwrap();
    service
        .expire_display(&mut session, Instant::now(), &mut effects)
        .unwrap();
    assert_eq!(session.draft.game.aspect_ratio, AspectRatio::Standard4x3);
    assert!(!session.draft.game.fullscreen);
    assert_eq!(session.edited_ids(), [SettingId::AspectRatio]);
    service.save(&mut session, &mut effects).unwrap();
    assert_eq!(profile.stored().game.aspect_ratio, AspectRatio::Standard4x3);
    assert!(!profile.stored().game.fullscreen);
}

#[test]
fn ordinary_reset_preview_starts_a_new_fullscreen_checkpoint_preserving_reset_ownership() {
    for reset_all in [false, true] {
        let profile = Profile::new();
        profile.write(
            br#"{"aspect_ratio":"Standard4x3"}"#,
            b"texture_filter = nearest\n",
        );
        let mut service = SettingsService::load_from_dir(
            Some(profile.current.clone()),
            SettingsOverrides {
                aspect_ratio: Some(AspectRatio::Standard4x3),
                ..Default::default()
            },
        );
        let mut session = service.begin_session(SettingsCaller::Application);
        if reset_all {
            session.reset_all();
        } else {
            session.reset_tab(SettingsTab::Screen);
        }
        let owned = session.edited_ids();
        let mut effects = Effects::new(&service);
        assert!(!session.draft.game.fullscreen);
        service.preview(&mut session, &mut effects).unwrap();
        assert!(session.display_edit_checkpoint.is_none());
        session.draft.game.fullscreen = true;
        session.mark_edited(SettingId::Fullscreen);
        service
            .preview_display(&mut session, Duration::ZERO, &mut effects)
            .unwrap();
        service.revert_display(&mut session, &mut effects).unwrap();
        assert_eq!(session.edited_ids(), owned);
        assert_eq!(session.draft.game.aspect_ratio, AspectRatio::Wide16x9);
        service.save(&mut session, &mut effects).unwrap();
        assert_eq!(profile.stored().game.aspect_ratio, AspectRatio::Wide16x9);
        assert_eq!(profile.stored().app.texture_filter, TextureFilter::Bilinear);
    }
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
fn reads_legacy_stores_without_creating_current_directory() {
    let profile = Profile::new();
    fs::create_dir(&profile.legacy).unwrap();
    fs::write(
        profile.legacy.join(GAME_FILE),
        br#"{"aspect_ratio":"Standard4x3"}"#,
    )
    .unwrap();
    fs::write(profile.legacy.join(APP_FILE), b"audio_volume = 0.35\n").unwrap();
    let mut service = profile.service();
    assert_eq!(
        service.effective().game.aspect_ratio,
        AspectRatio::Standard4x3
    );
    assert_eq!(service.effective().app.audio.volume, 0.35);
    assert!(!profile.current.exists());
    let mut session = service.begin_session(SettingsCaller::Startup);
    session.draft.app.audio.mute = true;
    let mut effects = Effects::new(&service);
    service.save(&mut session, &mut effects).unwrap();
    assert_eq!(
        fs::read(profile.legacy.join(APP_FILE)).unwrap(),
        b"audio_volume = 0.35\n"
    );
    assert!(profile.current.join(GAME_FILE).is_file());
    assert!(profile.current.join(APP_FILE).is_file());
}

#[test]
fn unrelated_saves_preserve_stored_choices_under_cli_overrides() {
    let profile = Profile::new();
    profile.write(
        br#"{"aspect_ratio":"Standard4x3"}"#,
        b"accuracy_preview = off\n",
    );
    let mut service = SettingsService::load_from_dir(
        Some(profile.current.clone()),
        SettingsOverrides {
            aspect_ratio: Some(AspectRatio::Wide16x9),
            accuracy_preview: Some(true),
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
    assert!(!stored.app.accuracy_preview);
    assert_eq!(service.effective().game.aspect_ratio, AspectRatio::Wide16x9);
    assert!(service.effective().app.accuracy_preview);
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
fn editing_one_font_field_retains_other_cli_font_overrides() {
    let profile = Profile::new();
    profile.write(b"{}", b"message_font_scale = 1\n");
    let mut service = SettingsService::load_from_dir(
        Some(profile.current.clone()),
        SettingsOverrides {
            message_font: Some(MessageFontRequest {
                cell_scale: 4,
                path: Some(PathBuf::from("cli-font.ttf")),
                ..MessageFontRequest::default()
            }),
            ..SettingsOverrides::default()
        },
    );
    let mut session = service.begin_session(SettingsCaller::Application);
    session.draft.app.message_font.cell_scale = 2;
    session.mark_edited(SettingId::MessageFontScale);
    let mut effects = Effects::new(&service);
    service.save(&mut session, &mut effects).unwrap();
    assert_eq!(profile.stored().app.message_font.cell_scale, 2);
    assert_eq!(profile.stored().app.message_font.path, None);
    let reopened = service.begin_session(SettingsCaller::Application);
    assert_eq!(
        reopened.draft.app.message_font.path,
        Some(PathBuf::from("cli-font.ttf"))
    );
    assert_eq!(reopened.draft.app.message_font.cell_scale, 2);
}

#[test]
fn deferred_output_is_configured_and_preflighted_without_live_switching() {
    let profile = Profile::new();
    profile.write(b"{}", b"audio_device =\n");
    let mut service = profile.service();
    let mut session = service.begin_session(SettingsCaller::Application);
    session.draft.app.audio.device = Some("Unavailable speakers".into());
    session.mark_edited(SettingId::AudioOutput);
    let mut effects = Effects::new(&service);
    service.save(&mut session, &mut effects).unwrap();
    assert_eq!(
        service.persisted().game.audio_device.as_deref(),
        Some("Unavailable speakers")
    );
    assert_eq!(
        service.persisted().app.audio.device.as_deref(),
        Some("Unavailable speakers")
    );
    assert_eq!(service.effective().game.audio_device, None);
    assert_eq!(effects.state.app.audio.device, None);
    assert_eq!(
        effects
            .preflight_target
            .as_ref()
            .unwrap()
            .app
            .audio
            .device
            .as_deref(),
        Some("Unavailable speakers")
    );
    assert!(service.pending_restart().contains(&SettingId::AudioOutput));
    assert_eq!(
        service
            .begin_session(SettingsCaller::Application)
            .draft
            .app
            .audio
            .device
            .as_deref(),
        Some("Unavailable speakers")
    );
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
fn display_timeout_does_not_turn_an_untouched_cli_choice_into_a_saved_edit() {
    let profile = Profile::new();
    profile.write(br#"{"aspect_ratio":"Standard4x3"}"#, b"");
    let mut service = SettingsService::load_from_dir(
        Some(profile.current.clone()),
        SettingsOverrides {
            aspect_ratio: Some(AspectRatio::Wide16x9),
            fullscreen: Some(true),
            ..SettingsOverrides::default()
        },
    );
    let mut session = service.begin_session(SettingsCaller::NewGame);
    let mut effects = Effects::new(&service);
    session.draft.game.fullscreen = false;
    session.mark_edited(SettingId::Fullscreen);
    service
        .preview_display(&mut session, Duration::ZERO, &mut effects)
        .unwrap();
    assert!(
        service
            .expire_display(&mut session, Instant::now(), &mut effects)
            .unwrap()
    );
    assert_eq!(session.draft.game.aspect_ratio, AspectRatio::Wide16x9);
    assert!(session.draft.game.fullscreen);
    assert!(!session.dirty());
    session.draft.app.audio.volume = 0.4;
    service.save(&mut session, &mut effects).unwrap();
    assert_eq!(profile.stored().game.aspect_ratio, AspectRatio::Standard4x3);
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
    assert_eq!(
        dirty.request_close(CloseIntent::Back),
        CloseRequest::ConfirmBack
    );
    assert!(dirty.needs_close_confirmation());
    assert!(matches!(
        dirty.request_close(CloseIntent::End),
        CloseRequest::Blocked(_)
    ));
    assert_eq!(
        dirty.requested_outcome(),
        Some(SettingsOutcome::ReturnToTitle)
    );
    assert_eq!(
        dirty.choose_close(CloseChoice::Save),
        CloseRequest::Save(SettingsOutcome::ReturnToTitle)
    );
    assert_eq!(
        dirty.request_close(CloseIntent::Back),
        CloseRequest::ConfirmBack
    );
    assert_eq!(
        dirty.choose_close(CloseChoice::Discard),
        CloseRequest::Discard(SettingsOutcome::ReturnToTitle)
    );
    assert_eq!(
        dirty.request_close(CloseIntent::Back),
        CloseRequest::ConfirmBack
    );
    assert_eq!(
        dirty.choose_close(CloseChoice::KeepEditing),
        CloseRequest::Stay
    );
    assert_eq!(dirty.requested_outcome(), None);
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
fn preflight_failure_after_preview_really_restores_the_host() {
    let profile = Profile::new();
    profile.write(b"{}", b"");
    let mut service = profile.service();
    let original = service.effective().clone();
    let mut session = service.begin_session(SettingsCaller::Application);
    session.draft.app.audio.volume = 0.25;
    let mut effects = Effects::new(&service);
    service.preview(&mut session, &mut effects).unwrap();
    effects.fail_preflight = true;
    assert!(service.save(&mut session, &mut effects).is_err());
    assert_eq!(effects.state, original);
    assert_eq!(service.effective(), &original);
    assert_eq!(effects.rollback_calls, 1);
    assert!(session.dirty());
}

#[test]
fn stage_failure_after_preview_never_replaces_first_store_and_restores_host() {
    let profile = Profile::new();
    profile.write(b"{}", b"");
    let mut service = profile.service();
    let original = service.effective().clone();
    let mut session = service.begin_session(SettingsCaller::Application);
    session.draft.app.audio.mute = true;
    let mut effects = Effects::new(&service);
    service.preview(&mut session, &mut effects).unwrap();
    fs::remove_file(profile.current.join(APP_FILE)).unwrap();
    fs::create_dir(profile.current.join(APP_FILE)).unwrap();
    assert!(service.save(&mut session, &mut effects).is_err());
    assert_eq!(fs::read(profile.current.join(GAME_FILE)).unwrap(), b"{}");
    assert_eq!(effects.state, original);
    assert_eq!(service.effective(), &original);
    assert!(!profile.current.join(TRANSACTION_DIR).exists());
}

#[test]
fn session_only_partial_apply_failure_rolls_back() {
    let mut service = SettingsService::from_settings(
        GameSettings::default(),
        AppSettings::default(),
        SettingsOverrides::default(),
    );
    let original = service.effective().clone();
    let mut session = service.begin_session(SettingsCaller::Application);
    session.draft.game.fullscreen = true;
    let mut effects = Effects::new(&service);
    effects.fail_apply = true;
    assert!(service.save(&mut session, &mut effects).is_err());
    assert_eq!(effects.state, original);
    assert_eq!(service.effective(), &original);
    assert_eq!(effects.rollback_calls, 1);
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
fn interrupted_first_migration_removes_new_store_and_preserves_legacy_fallback() {
    let profile = Profile::new();
    fs::create_dir(&profile.legacy).unwrap();
    fs::write(
        profile.legacy.join(GAME_FILE),
        br#"{"aspect_ratio":"Standard4x3"}"#,
    )
    .unwrap();
    fs::write(profile.legacy.join(APP_FILE), b"audio_volume = 0.6\n").unwrap();
    let mut changed = profile.stored();
    fs::create_dir(&profile.current).unwrap();
    changed.game.fullscreen = true;
    let transaction = Transaction::stage(&profile.current, &changed).unwrap();
    transaction.install().unwrap();
    drop(transaction);
    let recovered = profile.service();
    assert_eq!(
        recovered.persisted().game.aspect_ratio,
        AspectRatio::Standard4x3
    );
    assert_eq!(recovered.persisted().app.audio.volume, 0.6);
    assert!(!profile.current.join(GAME_FILE).exists());
    assert!(!profile.current.join(APP_FILE).exists());
    assert!(profile.legacy.join(GAME_FILE).is_file());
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

    // Recover the original backup, then retry the same retained draft.
    fs::write(profile.current.join(TRANSACTION_DIR).join("old-0"), b"{}").unwrap();
    service.save(&mut session, &mut effects).unwrap();
    assert!(service.persisted_is_known);
    assert!(service.effective_is_known);
    assert!(profile.stored().app.audio.mute);
    assert!(!profile.current.join(TRANSACTION_DIR).exists());
}

#[test]
fn rejected_preview_preserves_existing_uncertainty_in_the_reported_state() {
    let mut service = SettingsService::from_settings(
        GameSettings::default(),
        AppSettings::default(),
        SettingsOverrides::default(),
    );
    service.persisted_is_known = false;
    service.effective_is_known = false;
    let mut session = service.begin_session(SettingsCaller::Application);
    let mut effects = Effects::new(&service);
    effects.fail_preflight = true;
    let error = service.preview(&mut session, &mut effects).unwrap_err();
    assert!(!error.configured_is_known);
    assert!(!error.effective_is_known);
    assert!(!service.persisted_is_known);
    assert!(!service.effective_is_known);
    effects.fail_preflight = false;
    session.draft.app.audio.volume = f32::NAN;
    let error = service.preview(&mut session, &mut effects).unwrap_err();
    assert!(!error.configured_is_known);
    assert!(!error.effective_is_known);
    assert_eq!(effects.rollback_calls, 0);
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
fn audio_language_round_trip_stays_independent_of_recording_preferences() {
    let parsed = config::parse_app_settings(
        "audio_primary_language = japanese\naudio_alternate_voice_source = jp.iso\naudio_voice_source_2 = recording.iso\naudio_device_2 = cable\naudio_dual_voice_wait = on\naudio_output_mode = mono\n",
    );
    let serialized = parsed.serialized().unwrap();
    let reparsed = config::parse_app_settings(std::str::from_utf8(&serialized).unwrap());
    assert_eq!(parsed, reparsed);
    assert_eq!(
        reparsed.audio.primary_language,
        Some(crate::audio_language::AudioLanguage::Japanese)
    );
    assert_eq!(
        reparsed.audio.alternate_voice_source,
        Some(PathBuf::from("jp.iso"))
    );
    assert_eq!(
        reparsed.audio.voice_source_2,
        Some(PathBuf::from("recording.iso"))
    );
    assert_eq!(reparsed.audio.device_2.as_deref(), Some("cable"));
    assert!(reparsed.audio.dual_voice_wait);
}

#[test]
fn controls_tab_reset_keeps_selected_profile_and_inactive_advanced_overrides() {
    use crate::game_actions::{ActionBinding, PhysicalBinding};
    use crate::game_settings::{ControllerProfile, Ps2Button};
    let mut game = GameSettings::default();
    let mut profile = ControllerProfile::built_in("selected-controller".into(), true, false);
    let advanced = ActionBinding {
        action: "menu.confirm".into(),
        bindings: vec![PhysicalBinding::Button(13)],
    };
    profile.actions = Some(vec![advanced.clone()]);
    profile.mode = ControlsMode::Simple;
    profile
        .base_mapping
        .as_mut()
        .unwrap()
        .buttons
        .iter_mut()
        .find(|binding| binding.target == Ps2Button::Cross)
        .unwrap()
        .controller = Some(PhysicalBinding::Button(12));
    game.selected_device = Some(profile.device_id.clone());
    game.profiles.push(profile);
    let service =
        SettingsService::from_settings(game, AppSettings::default(), SettingsOverrides::default());
    let mut session = service.begin_session(SettingsCaller::Application);
    session.reset_tab(SettingsTab::Controls);
    assert_eq!(
        session.draft.game.selected_device.as_deref(),
        Some("selected-controller")
    );
    let reset = session.draft.game.selected_profile().unwrap();
    assert_eq!(reset.mode, ControlsMode::Simple);
    assert_eq!(
        reset.actions.as_deref(),
        Some([advanced.clone()].as_slice())
    );
    assert_eq!(
        reset
            .base_mapping
            .as_ref()
            .unwrap()
            .buttons
            .iter()
            .find(|binding| binding.target == Ps2Button::Cross)
            .unwrap()
            .controller,
        Some(PhysicalBinding::Button(0))
    );
    session.draft.game.selected_profile_mut().unwrap().mode = ControlsMode::Advanced;
    let base = session
        .draft
        .game
        .selected_profile()
        .unwrap()
        .base_mapping
        .clone();
    session.reset_tab(SettingsTab::Controls);
    assert_eq!(
        session.draft.game.selected_profile().unwrap().base_mapping,
        base
    );
    let reset = session.draft.game.selected_profile().unwrap();
    assert_eq!(reset.mode, ControlsMode::Simple);
    assert_eq!(reset.actions.as_deref(), Some([advanced].as_slice()));
    assert_eq!(reset.stick_deadzone, 0.15);
    assert_eq!(reset.trigger_deadzone, 0.10);
    assert_eq!(reset.direction_threshold, 0.5);
}

#[test]
fn automatic_source_remembering_does_not_own_display_audio_or_controls() {
    let profile = Profile::new();
    profile.write(
        br#"{"aspect_ratio":"Standard4x3","audio_device":"speakers"}"#,
        b"audio_device = older\naudio_mute = true\n",
    );
    let before = profile.stored();
    save_game_boot_source_in(true, Some(Path::new("new-source.iso")), &profile.current).unwrap();
    let after = profile.stored();
    assert_eq!(after.game.aspect_ratio, before.game.aspect_ratio);
    assert_eq!(after.game.audio_device, before.game.audio_device);
    assert_eq!(after.game.profiles, before.game.profiles);
    assert_eq!(after.app.audio.mute, before.app.audio.mute);
    assert_eq!(
        after.game.boot_source,
        Some(PathBuf::from("new-source.iso"))
    );
    save_game_boot_source_in(
        false,
        Some(Path::new("ignored-source.iso")),
        &profile.current,
    )
    .unwrap();
    assert_eq!(profile.stored().game.boot_source, None);
}

#[test]
fn legacy_game_adapter_merges_its_changes_without_replacing_other_editor_choices() {
    let profile = Profile::new();
    profile.write(b"{}", b"audio_volume = 0.8\n");
    let baseline = profile.stored().game;
    let mut candidate = baseline.clone();
    candidate.fullscreen = true;
    let mut service = profile.service();
    let mut session = service.begin_session(SettingsCaller::Application);
    session.draft.game.aspect_ratio = AspectRatio::Standard4x3;
    session.draft.app.audio.device = Some("other-editor-output".into());
    session.mark_edited(SettingId::AudioOutput);
    let mut effects = Effects::new(&service);
    service.save(&mut session, &mut effects).unwrap();
    save_game_changes_in(Some(&baseline), &candidate, &profile.current).unwrap();
    let after = profile.stored();
    assert!(after.game.fullscreen);
    assert_eq!(after.game.aspect_ratio, AspectRatio::Standard4x3);
    assert_eq!(
        after.game.audio_device.as_deref(),
        Some("other-editor-output")
    );
    assert_eq!(
        after.app.audio.device.as_deref(),
        Some("other-editor-output")
    );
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
    session.draft.app.audio.device = Some("next-session-output".into());
    session.mark_edited(SettingId::AudioOutput);
    let mut effects = Effects::new(&service);
    service.save(&mut session, &mut effects).unwrap();
    assert_eq!(effects.state.app.audio.primary_language, None);
    assert!(!service.pending_restart().is_empty());
    service.promote_pending_with_effects(&mut effects).unwrap();
    assert_eq!(
        effects.state.app.audio.primary_language,
        Some(crate::audio_language::AudioLanguage::Japanese)
    );
    assert_eq!(
        effects.state.app.audio.device.as_deref(),
        Some("next-session-output")
    );
    assert_eq!(effects.state.game.aspect_ratio, AspectRatio::Wide16x9);
    assert!(service.pending_restart().is_empty());
}

#[test]
fn incomplete_preparation_manifest_cannot_change_preferences() {
    let profile = Profile::new();
    profile.write(b"{}", b"audio_volume = 0.8\n");
    let root = profile.current.join(TRANSACTION_DIR);
    fs::create_dir(&root).unwrap();
    fs::write(root.join("manifest.preparing"), b"{truncated").unwrap();
    fs::write(root.join("new-0"), b"not installed").unwrap();
    let loaded = profile.service();
    assert!(!loaded.persisted().game.fullscreen);
    assert_eq!(loaded.persisted().app.audio.volume, 0.8);
    assert_eq!(fs::read(profile.current.join(GAME_FILE)).unwrap(), b"{}");
    assert!(!root.exists());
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
fn viewer_cli_overrides_survive_unrelated_saves_without_becoming_preferences() {
    let profile = Profile::new();
    profile.write(
        br#"{"audio_device":"saved-output"}"#,
        b"message_font_scale = 1\nmessage_font_file = saved-font.ttf\n",
    );
    let mut viewer = AppSettings::load_from_dir(Some(profile.current.clone()));
    viewer.audio.device = Some("cli-output".into());
    viewer.message_font.cell_scale = 4;
    viewer.message_font.path = Some(PathBuf::from("cli-font.ttf"));
    viewer.movie_decoder = MovieDecoderSetting::Explicit(PathBuf::from("cli-ffmpeg.exe"));
    viewer.mark_session_overrides();
    viewer.audio.volume = 0.5;
    viewer.save();
    let stored = profile.stored();
    assert_eq!(stored.app.audio.device.as_deref(), Some("saved-output"));
    assert_eq!(stored.game.audio_device.as_deref(), Some("saved-output"));
    assert_eq!(stored.app.message_font.cell_scale, 1);
    assert_eq!(
        stored.app.message_font.path,
        Some(PathBuf::from("saved-font.ttf"))
    );
    assert_eq!(stored.app.movie_decoder, MovieDecoderSetting::default());
    assert_eq!(viewer.audio.device.as_deref(), Some("cli-output"));
    assert_eq!(viewer.message_font.cell_scale, 4);
    assert_eq!(
        viewer.message_font.path,
        Some(PathBuf::from("cli-font.ttf"))
    );
    viewer.message_font.cell_scale = 2;
    viewer.save();
    assert_eq!(profile.stored().app.message_font.cell_scale, 2);
    assert_eq!(
        profile.stored().app.message_font.path,
        Some(PathBuf::from("saved-font.ttf"))
    );
    assert_eq!(
        viewer.message_font.path,
        Some(PathBuf::from("cli-font.ttf"))
    );
    viewer.audio.device = None;
    viewer.save();
    assert_eq!(profile.stored().game.audio_device, None);
    assert_eq!(profile.stored().app.audio.device, None);
}

#[test]
fn fullscreen_shortcut_override_survives_next_session_and_unrelated_save() {
    let profile = Profile::new();
    profile.write(br#"{"fullscreen":false}"#, b"");
    let mut service = profile.service();
    service.set_session_fullscreen(true);
    let mut session = service.begin_session(SettingsCaller::Application);
    session.draft.app.audio.mute = true;
    let mut effects = Effects::new(&service);
    service.save(&mut session, &mut effects).unwrap();
    assert!(!profile.stored().game.fullscreen);
    assert!(service.effective().game.fullscreen);
    assert!(service.promote_pending().game.fullscreen);
    let mut explicit = service.begin_session(SettingsCaller::Application);
    explicit.mark_edited(SettingId::Fullscreen);
    service.save(&mut explicit, &mut effects).unwrap();
    assert!(profile.stored().game.fullscreen);
}

#[test]
fn host_rollback_failure_reports_uncertain_effective_state_without_claiming_a_journal() {
    let profile = Profile::new();
    profile.write(b"{}", b"");
    let mut service = profile.service();
    let mut session = service.begin_session(SettingsCaller::Application);
    session.draft.app.audio.volume = 0.4;
    let mut effects = Effects::new(&service);
    effects.fail_apply = true;
    effects.fail_rollback = true;
    let error = service.save(&mut session, &mut effects).unwrap_err();
    assert!(error.configured_is_known);
    assert!(!error.effective_is_known);
    assert!(!service.effective_is_known);
    assert!(service.persisted_is_known);
    assert!(error.to_string().contains("Effective state: unknown"));
    assert!(!error.to_string().contains("journal is retained"));
    assert_eq!(fs::read(profile.current.join(GAME_FILE)).unwrap(), b"{}");
    assert!(!profile.current.join(TRANSACTION_DIR).exists());
}

#[test]
fn missing_audio_output_stays_configured_and_pending_clears_when_it_returns() {
    let profile = Profile::new();
    profile.write(
        br#"{"audio_device":"Saved speakers"}"#,
        b"audio_device = Saved speakers\n",
    );
    let mut service = profile.service();
    service.set_effective_audio_device(None);
    assert!(service.pending_restart().contains(&SettingId::AudioOutput));
    let mut session = service.begin_session(SettingsCaller::Application);
    assert_eq!(
        session.draft.app.audio.device.as_deref(),
        Some("Saved speakers")
    );
    assert_eq!(
        session.draft.game.audio_device.as_deref(),
        Some("Saved speakers")
    );
    assert!(!session.dirty());
    session.draft.app.audio.mute = true;
    let mut effects = Effects::new(&service);
    service.save(&mut session, &mut effects).unwrap();
    assert_eq!(
        profile.stored().app.audio.device.as_deref(),
        Some("Saved speakers")
    );
    assert_eq!(effects.state.app.audio.device, None);
    assert!(service.pending_restart().contains(&SettingId::AudioOutput));
    service.set_effective_audio_device(Some("Saved speakers".into()));
    assert!(!service.pending_restart().contains(&SettingId::AudioOutput));
}

#[test]
fn audio_output_pending_compares_the_explicit_override_without_persisting_it() {
    let profile = Profile::new();
    profile.write(
        br#"{"audio_device":"Saved speakers"}"#,
        b"audio_device = Saved speakers\n",
    );
    let mut service = SettingsService::load_from_dir(
        Some(profile.current.clone()),
        SettingsOverrides {
            audio_device: Some(Some("CLI speakers".into())),
            ..Default::default()
        },
    );
    service.set_effective_audio_device(Some("CLI speakers".into()));
    assert!(!service.pending_restart().contains(&SettingId::AudioOutput));
    service.set_effective_audio_device(None);
    assert!(service.pending_restart().contains(&SettingId::AudioOutput));
    let mut session = service.begin_session(SettingsCaller::Application);
    assert_eq!(
        session.draft.app.audio.device.as_deref(),
        Some("CLI speakers")
    );
    assert!(!session.dirty());
    session.draft.app.audio.mute = true;
    let mut effects = Effects::new(&service);
    service.save(&mut session, &mut effects).unwrap();
    assert_eq!(
        profile.stored().app.audio.device.as_deref(),
        Some("Saved speakers")
    );
    assert!(service.pending_restart().contains(&SettingId::AudioOutput));
    service.set_effective_audio_device(Some("CLI speakers".into()));
    assert!(!service.pending_restart().contains(&SettingId::AudioOutput));
    let mut explicit = service.begin_session(SettingsCaller::Application);
    explicit.draft.app.audio.device = None;
    explicit.mark_edited(SettingId::AudioOutput);
    service.set_effective_audio_device(None);
    service.save(&mut explicit, &mut effects).unwrap();
    assert_eq!(profile.stored().game.audio_device, None);
    assert!(!service.pending_restart().contains(&SettingId::AudioOutput));
}

#[test]
fn resolved_automatic_audio_language_does_not_become_an_unsaved_preference() {
    let profile = Profile::new();
    profile.write(b"{}", b"");
    let mut service = profile.service();
    service.set_effective_primary_language(Some(crate::audio_language::AudioLanguage::English));
    let mut session = service.begin_session(SettingsCaller::Application);
    assert_eq!(session.draft.app.audio.primary_language, None);
    assert!(!session.dirty());
    session.draft.app.audio.mute = true;
    let mut effects = Effects::new(&service);
    service.save(&mut session, &mut effects).unwrap();
    assert_eq!(profile.stored().app.audio.primary_language, None);
    assert!(
        !service
            .pending_restart()
            .contains(&SettingId::AudioLanguage)
    );
}

#[test]
fn inventory_identifies_backend_operations_and_unavailable_rows() {
    let mut service = SettingsService::from_settings(
        GameSettings::default(),
        AppSettings::default(),
        SettingsOverrides::default(),
    );
    service.set_capability(SettingId::MessageFont, SettingCapability::live());
    service.set_capability(SettingId::BootSource, SettingCapability::live());
    // The active-game host binds native configuration before exposing this
    // inventory. Startup's absent configuration is a contextual disable.
    service.set_capability(SettingId::BattleCamera, SettingCapability::live());
    let inventory = service.inventory();
    assert_eq!(inventory.len(), SettingId::ALL.len());
    let stable_ids: BTreeSet<_> = inventory.iter().map(|entry| entry.id.stable_id()).collect();
    assert_eq!(stable_ids.len(), inventory.len());
    for entry in &inventory {
        for value in [
            entry.owning_preference,
            entry.allowed_values,
            entry.default,
            entry.supported_contexts,
            entry.preview_operation,
            entry.apply_operation,
            entry.rollback_operation,
            entry.persistence_mapping,
            entry.apply_boundary,
        ] {
            assert!(
                !value.is_empty(),
                "empty metadata for {}",
                entry.id.stable_id()
            );
        }
        if entry.capability.support == SettingSupport::Unsupported {
            assert!(!entry.capability.preview);
            assert!(!entry.restart_required);
            assert!(entry.apply_operation.starts_with("None;"));
            assert!(entry.persistence_mapping.starts_with("None;"));
        }
    }
    let find = |id| inventory.iter().find(|entry| entry.id == id).unwrap();
    assert!(
        find(SettingId::BattleCamera)
            .apply_operation
            .contains("recorded Sync")
    );
    assert_eq!(
        find(SettingId::BattleCamera).persistence_mapping,
        "Native game configuration and normal save"
    );
    assert!(
        find(SettingId::AudioOutput)
            .persistence_mapping
            .contains("game-settings.json:")
    );
    assert!(
        find(SettingId::AudioOutput)
            .persistence_mapping
            .contains("settings.txt:")
    );
    assert_eq!(
        find(SettingId::PreloadTriggerMap).capability.support,
        SettingSupport::ViewerOnly
    );
    assert!(
        find(SettingId::MessageFont)
            .preview_operation
            .contains("OverlayAssets")
    );
    assert!(
        find(SettingId::BootSource)
            .apply_boundary
            .contains("future boot")
    );
}

#[test]
fn explicit_viewer_cli_values_equal_to_disk_survive_a_newer_editor_save() {
    let profile = Profile::new();
    profile.write(
        br#"{"audio_device":"Saved speakers"}"#,
        b"audio_device = Saved speakers\nmessage_font_file = saved-font.ttf\n",
    );
    let mut viewer = AppSettings::load_from_dir(Some(profile.current.clone()));
    // These explicit flags happen to select the choices already on disk.
    viewer.mark_session_overrides_for([
        SettingId::AudioOutput,
        SettingId::MessageFontPath,
        SettingId::MovieDecoder,
    ]);
    let mut service = profile.service();
    let mut native = service.begin_session(SettingsCaller::Application);
    native.draft.app.audio.device = Some("New speakers".into());
    native.mark_edited(SettingId::AudioOutput);
    native.draft.app.message_font.path = Some(PathBuf::from("new-font.ttf"));
    native.draft.app.movie_decoder =
        MovieDecoderSetting::Explicit(PathBuf::from("new-decoder.exe"));
    let mut effects = Effects::new(&service);
    service.save(&mut native, &mut effects).unwrap();
    viewer.audio.mute = true;
    viewer.save();
    let stored = profile.stored();
    assert_eq!(stored.app.audio.device.as_deref(), Some("New speakers"));
    assert_eq!(
        stored.app.message_font.path,
        Some(PathBuf::from("new-font.ttf"))
    );
    assert_eq!(
        stored.app.movie_decoder,
        MovieDecoderSetting::Explicit(PathBuf::from("new-decoder.exe"))
    );
    assert!(stored.app.audio.mute);
    assert_eq!(viewer.audio.device.as_deref(), Some("Saved speakers"));
    assert_eq!(
        viewer.message_font.path,
        Some(PathBuf::from("saved-font.ttf"))
    );
    assert_eq!(viewer.movie_decoder, MovieDecoderSetting::default());
    viewer.audio.volume = 0.4;
    viewer.save();
    assert_eq!(
        profile.stored().game.audio_device.as_deref(),
        Some("New speakers")
    );
    assert_eq!(viewer.audio.device.as_deref(), Some("Saved speakers"));
}

#[test]
fn native_battle_camera_change_survives_host_save_and_discard_keeps_the_original() {
    let mut service = SettingsService::from_settings(
        GameSettings::default(),
        AppSettings::default(),
        SettingsOverrides::default(),
    );
    service.set_capability(SettingId::BattleCamera, SettingCapability::live());
    let mut effects = Effects::new(&service);
    let mut session = service.begin_session(SettingsCaller::Camp);
    session.bind_native_battle_camera(0);
    session.draft.game.battle_camera_homing = true;
    session.mark_edited(SettingId::BattleCamera);
    assert_eq!(
        session.request_close(CloseIntent::Back),
        CloseRequest::ConfirmBack
    );
    assert!(matches!(
        session.choose_close(CloseChoice::Save),
        CloseRequest::Save(_)
    ));
    service.save(&mut session, &mut effects).unwrap();
    assert!(!session.dirty());
    assert!(
        session.native_battle_camera_changed(),
        "native completion follows host save"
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
    session.draft.game.battle_camera_homing = false;
    session.mark_edited(SettingId::BattleCamera);
    service.discard(&mut session, &mut effects).unwrap();
    assert!(session.draft.game.battle_camera_homing);
    assert!(!session.native_battle_camera_changed());
}
