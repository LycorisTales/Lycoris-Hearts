use super::*;

struct ConfigProfile {
    root: PathBuf,
    fixtures: PathBuf,
    current: PathBuf,
    legacy: PathBuf,
}

impl ConfigProfile {
    fn new() -> Self {
        static NEXT_PROFILE: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let workspace = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../..")
            .canonicalize()
            .unwrap();
        let fixtures = workspace.join("target/test-fixtures/config");
        fs::create_dir_all(&fixtures).unwrap();
        let fixtures = fixtures.canonicalize().unwrap();
        assert!(fixtures.starts_with(&workspace));
        let unique = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let sequence = NEXT_PROFILE.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let root = fixtures.join(format!("{}-{unique}-{sequence}", std::process::id()));
        fs::create_dir(&root).unwrap();
        let current = root.join("Lycoris Tales");
        let legacy = root.join("lycoris-tales");
        fs::create_dir(&legacy).unwrap();
        Self {
            root,
            fixtures,
            current,
            legacy,
        }
    }
}

impl Drop for ConfigProfile {
    fn drop(&mut self) {
        let root = self.root.canonicalize().unwrap();
        assert!(root.starts_with(&self.fixtures) && root != self.fixtures);
        fs::remove_dir_all(root).unwrap();
    }
}

#[test]
fn legacy_preferences_are_read_but_only_current_preferences_are_written() {
    let profile = ConfigProfile::new();
    let old_settings = b"audio_enabled = false\naudio_volume = 0.25\n";
    let old_recent = b"older-source.iso\n";
    let unknown_save = b"\0synthetic save\xff";
    fs::write(profile.legacy.join(SETTINGS_FILE_NAME), old_settings).unwrap();
    fs::write(profile.legacy.join(FILE_NAME), old_recent).unwrap();
    fs::write(profile.legacy.join("game-settings.json"), b"{}").unwrap();
    fs::write(profile.legacy.join("unknown-save.bin"), unknown_save).unwrap();

    let mut settings = AppSettings::load_from_dir(Some(profile.current.clone()));
    let mut recent = RecentSources::load_from_dir(Some(profile.current.clone()));
    assert!(!settings.audio.enabled);
    assert_eq!(settings.audio.volume, 0.25);
    assert_eq!(recent.entries(), &["older-source.iso"]);
    assert_eq!(
        read_config_path_in(&profile.current, "game-settings.json"),
        profile.legacy.join("game-settings.json")
    );
    assert!(
        !profile.current.exists(),
        "reading must not create a directory"
    );

    fs::create_dir(&profile.current).unwrap();
    let current_save = profile.current.join("unknown-save.bin");
    fs::write(&current_save, b"newer synthetic save").unwrap();
    settings.audio.volume = 0.75;
    settings.save();
    recent.remember("newer-source.iso");

    assert_eq!(
        AppSettings::read(&profile.current.join(SETTINGS_FILE_NAME))
            .unwrap()
            .audio
            .volume,
        0.75
    );
    assert_eq!(
        RecentSources::read(&profile.current.join(FILE_NAME)).unwrap(),
        ["newer-source.iso", "older-source.iso"]
    );
    assert_eq!(
        fs::read(profile.legacy.join(SETTINGS_FILE_NAME)).unwrap(),
        old_settings
    );
    assert_eq!(
        fs::read(profile.legacy.join(FILE_NAME)).unwrap(),
        old_recent
    );
    assert_eq!(
        fs::read(profile.legacy.join("unknown-save.bin")).unwrap(),
        unknown_save
    );
    assert_eq!(fs::read(current_save).unwrap(), b"newer synthetic save");
    assert_eq!(
        fs::read(profile.legacy.join("game-settings.json")).unwrap(),
        b"{}"
    );
    // The shared adapter stages both stores when migrating preferences. It
    // creates the current game store while leaving its legacy source intact.
    assert!(profile.current.join("game-settings.json").is_file());
    assert_eq!(
        crate::game_settings::GameSettings::read(&profile.current.join("game-settings.json"))
            .unwrap()
            .audio_device,
        None
    );
}

#[test]
fn current_preferences_take_precedence_over_legacy_preferences() {
    let profile = ConfigProfile::new();
    fs::create_dir(&profile.current).unwrap();
    fs::write(
        profile.legacy.join(SETTINGS_FILE_NAME),
        b"audio_volume = 0.25",
    )
    .unwrap();
    fs::write(
        profile.current.join(SETTINGS_FILE_NAME),
        b"audio_volume = 0.75",
    )
    .unwrap();
    fs::write(profile.legacy.join(FILE_NAME), b"older-source.iso").unwrap();
    fs::write(profile.current.join(FILE_NAME), b"newer-source.iso").unwrap();
    fs::write(profile.legacy.join("game-settings.json"), b"{}").unwrap();
    fs::write(
        profile.current.join("game-settings.json"),
        b"{\"fullscreen\":true}",
    )
    .unwrap();

    assert_eq!(
        AppSettings::load_from_dir(Some(profile.current.clone()))
            .audio
            .volume,
        0.75
    );
    assert_eq!(
        RecentSources::load_from_dir(Some(profile.current.clone())).entries(),
        &["newer-source.iso"]
    );
    assert_eq!(
        read_config_path_in(&profile.current, "game-settings.json"),
        profile.current.join("game-settings.json")
    );
}

#[test]
fn unreadable_current_preferences_do_not_fall_back_to_legacy_preferences() {
    let profile = ConfigProfile::new();
    fs::create_dir(&profile.current).unwrap();
    fs::write(
        profile.legacy.join(SETTINGS_FILE_NAME),
        b"audio_enabled = false",
    )
    .unwrap();
    fs::write(profile.current.join(SETTINGS_FILE_NAME), [0xff]).unwrap();
    fs::write(profile.legacy.join(FILE_NAME), b"older-source.iso").unwrap();
    fs::create_dir(profile.current.join(FILE_NAME)).unwrap();
    fs::write(profile.legacy.join("game-settings.json"), b"{}").unwrap();
    fs::write(profile.current.join("game-settings.json"), b"invalid").unwrap();

    let settings = AppSettings::load_from_dir(Some(profile.current.clone()));
    let recent = RecentSources::load_from_dir(Some(profile.current.clone()));
    assert!(settings.audio.enabled);
    assert!(settings.status.starts_with("settings unreadable:"));
    assert!(recent.entries().is_empty());
    assert!(recent.status.starts_with("recent sources unreadable:"));
    assert_eq!(
        read_config_path_in(&profile.current, "game-settings.json"),
        profile.current.join("game-settings.json")
    );
}

#[test]
fn settings_round_trip_through_the_key_value_grammar() {
    let text = "audio_enabled = false\naudio_mute = true\naudio_volume = 0.25\n";
    let audio = parse_settings(text);
    assert!(!audio.enabled);
    assert!(audio.mute);
    assert!((audio.volume - 0.25).abs() < 1e-6);
}

/// The SAC tables are built in. A settings file from before that still names
/// the three retired `audio_table_N` overrides: they parse without effect and
/// are never written back.
#[test]
fn retired_sac_table_keys_are_ignored_and_not_written_back() {
    let text = "audio_mute = true\naudio_table_0 = C:/tables/pass1.bin\naudio_table_1 = \
                C:/tables/idct.bin\naudio_table_2 = C:/tables/pass3.bin\n";
    let legacy = parse_app_settings(text);
    assert_eq!(legacy, parse_app_settings("audio_mute = true\n"));
    let written = String::from_utf8(legacy.serialized().unwrap()).unwrap();
    assert!(!written.contains("audio_table"), "{written}");
    assert!(written.lines().any(|line| line == "audio_mute = true"));
}

#[test]
fn retired_movie_decoder_keys_still_load_and_are_not_written_back() {
    // A file written while movies could be decoded by an external program.
    let legacy = parse_app_settings(
        "movie_decoder_path_name = ffmpeg\nmovie_decoder_executable = C:/tools/decoder.exe\nmovie_decoder = builtin\ndepth_of_field = off\n",
    );
    assert_eq!(legacy.depth_of_field, DepthOfFieldSetting::Off);
    assert_eq!(legacy, parse_app_settings("depth_of_field = off\n"));
    let text = String::from_utf8(legacy.serialized().unwrap()).unwrap();
    assert!(!text.contains("movie_decoder"), "{text}");
    assert!(text.lines().any(|line| line == "depth_of_field = off"));
}

/// The game always keeps playing past behavior the port has not implemented.
/// A file from when that was a choice still loads; the line is dropped.
#[test]
fn retired_accuracy_preview_key_still_loads_and_is_not_written_back() {
    for value in ["on", "off"] {
        let legacy = parse_app_settings(&format!(
            "accuracy_preview = {value}\ndepth_of_field = off\n"
        ));
        assert_eq!(legacy, parse_app_settings("depth_of_field = off\n"));
        let text = String::from_utf8(legacy.serialized().unwrap()).unwrap();
        assert!(!text.contains("accuracy_preview"), "{text}");
        assert!(text.lines().any(|line| line == "depth_of_field = off"));
    }
}

#[test]
fn anti_aliasing_round_trips_its_setting_and_sample_count() {
    for mode in AntiAliasing::ALL {
        assert_eq!(AntiAliasing::parse(mode.setting()), Some(mode));
        if !mode.fxaa() {
            assert_eq!(AntiAliasing::parse(&mode.samples().to_string()), Some(mode));
        }
        let text = format!("anti_aliasing = {}\n", mode.setting());
        assert_eq!(parse_app_settings(&text).anti_aliasing, mode);
    }
    assert_eq!(AntiAliasing::default().samples(), 4);
    assert_eq!(AntiAliasing::parse("16x"), None);
    for size in Resolution::ALL {
        assert_eq!(Resolution::parse(size.setting()), Some(size));
        let text = format!("resolution = {}\n", size.setting());
        assert_eq!(parse_app_settings(&text).resolution, size);
    }
    assert_eq!(Resolution::default().size(), Some([1280, 720]));
}

#[test]
fn speaker_angles_round_trip_and_default_to_the_retail_bits() {
    let defaults = AudioSettings::default();
    assert_eq!(
        defaults.speaker_radians().map(f32::to_bits),
        lycoris_engine::game_state::DEFAULT_SPEAKER_ANGLES.map(f32::to_bits)
    );
    let mut settings = AppSettings::default();
    settings.audio.speaker_angles = [30, 150, 200, 340];
    let text = String::from_utf8(settings.serialized().unwrap()).unwrap();
    assert!(
        text.lines()
            .any(|line| line == "audio_speaker_angles = 30,150,200,340")
    );
    assert_eq!(
        parse_app_settings(&text).audio.speaker_angles,
        [30, 150, 200, 340]
    );
    for malformed in ["1,2,3", "1,2,3,360", "a,b,c,d"] {
        let text = format!("audio_speaker_angles = {malformed}\n");
        assert_eq!(
            parse_settings(&text).speaker_angles,
            DEFAULT_SPEAKER_DEGREES
        );
    }
}

#[test]
fn a_partial_or_malformed_settings_file_keeps_the_defaults() {
    // Unknown keys, comments and junk lines are ignored, not fatal.
    let audio = parse_settings("# comment\nnonsense\naudio_enabled = perhaps\n");
    assert!(audio.enabled, "an unparsable value keeps the default");
    // Volume is clamped into the range the control offers.
    assert!((parse_settings("audio_volume = 9").volume - 1.0).abs() < f32::EPSILON);
    assert!(parse_settings("audio_volume = -1").volume.abs() < f32::EPSILON);
    assert!(
        (parse_settings("audio_volume = NaN").volume - 1.0).abs() < f32::EPSILON,
        "a non-finite volume is refused rather than silencing the run"
    );
}

#[test]
fn newest_first_deduplicated_and_bounded() {
    let mut recent = super::RecentSources {
        entries: Vec::new(),
        file: None,
        status: String::new(),
    };
    for index in 0..super::MAX_ENTRIES + 3 {
        recent.remember(&format!("path{index}"));
    }
    assert_eq!(recent.entries().len(), super::MAX_ENTRIES);
    assert_eq!(recent.entries().first().map(String::as_str), Some("path10"));
    recent.remember("path10");
    assert_eq!(recent.entries().len(), super::MAX_ENTRIES);
    recent.remember("   ");
    assert_eq!(recent.entries().first().map(String::as_str), Some("path10"));
}
