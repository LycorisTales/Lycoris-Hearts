use super::*;

struct ConfigProfile {
    root: PathBuf,
    fixtures: PathBuf,
    current: PathBuf,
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
        Self {
            root,
            fixtures,
            current,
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
fn unreadable_preferences_keep_the_defaults_and_say_so() {
    let profile = ConfigProfile::new();
    fs::create_dir(&profile.current).unwrap();
    fs::write(profile.current.join(SETTINGS_FILE_NAME), [0xff]).unwrap();
    fs::create_dir(profile.current.join(FILE_NAME)).unwrap();
    fs::write(profile.current.join("game-settings.json"), b"invalid").unwrap();

    let settings = AppSettings::load_from_dir(Some(profile.current.clone()));
    let recent = RecentSources::load_from_dir(Some(profile.current.clone()));
    assert!(settings.audio.enabled);
    assert!(settings.status.starts_with("settings unreadable:"));
    assert!(recent.entries().is_empty());
    assert!(recent.status.starts_with("recent sources unreadable:"));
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

/// Custom voices are written as a group and its exceptions. The older form,
/// every Japanese speaker's name, reads the same and is written back short.
#[test]
fn custom_voices_round_trip_in_short_form() {
    let rows = lycoris_formats::voice_cast::cast().rows();
    let names = |keep: &dyn Fn(bool) -> bool| -> BTreeSet<String> {
        rows.iter()
            .filter(|row| keep(row.human))
            .map(|row| row.name.to_owned())
            .collect()
    };
    let humans = names(&|human| human);
    let mut all_but_jack = names(&|_| true);
    all_but_jack.remove("Jack");
    let mut mixed_inverse = humans.clone();
    mixed_inverse.remove("Genius");
    mixed_inverse.insert("Zane".to_owned());
    let line = |text: &str| {
        text.lines()
            .find_map(|line| line.strip_prefix("audio_voice_custom_japanese = "))
            .map(str::to_owned)
    };
    for (japanese, written) in [
        (BTreeSet::new(), None),
        (["Ganz", "Jack"].map(String::from).into(), Some("Ganz|Jack")),
        (humans.clone(), Some("humans")),
        (all_but_jack, Some("all|-Jack")),
        (mixed_inverse, Some("humans|-Genius|+Zane")),
    ] {
        let mut settings = parse_app_settings("audio_voice_mix = custom\n");
        settings.audio.voice_custom_japanese = japanese.clone();
        let text = String::from_utf8(settings.serialized().unwrap()).unwrap();
        assert_eq!(line(&text).as_deref(), written);
        assert_eq!(
            parse_app_settings(&text).audio.voice_custom_japanese,
            japanese
        );
    }

    let legacy = humans.iter().map(String::as_str).collect::<Vec<_>>();
    let settings = parse_app_settings(&format!(
        "audio_voice_custom_japanese = {}\n",
        legacy.join("|")
    ));
    assert_eq!(settings.audio.voice_custom_japanese, humans);
    let text = String::from_utf8(settings.serialized().unwrap()).unwrap();
    assert_eq!(line(&text).as_deref(), Some("humans"));

    // Hand edits: any case, unknown names skipped.
    let edited = parse_app_settings("audio_voice_custom_japanese = HUMANS | -genius | Nobody\n");
    let mut expected = humans;
    expected.remove("Genius");
    assert_eq!(edited.audio.voice_custom_japanese, expected);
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
    assert_eq!(AntiAliasing::default(), AntiAliasing::Fxaa);
    assert_eq!(AntiAliasing::default().samples(), 1);
    assert_eq!(AntiAliasing::parse("16x"), None);
    for size in Resolution::ALL {
        assert_eq!(Resolution::parse(size.setting()), Some(size));
        let text = format!("resolution = {}\n", size.setting());
        assert_eq!(parse_app_settings(&text).resolution, size);
    }
    assert_eq!(Resolution::default().size(), [1280, 720]);
}

#[test]
fn speaker_angles_round_trip_and_default_to_the_game_bits() {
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

/// Each recording track is written only when it has a device, and Wait for
/// All Voices only when on; both read back.
#[test]
fn recording_tracks_are_written_compactly_and_round_trip() {
    let text = String::from_utf8(AppSettings::default().serialized().unwrap()).unwrap();
    assert!(
        !text
            .lines()
            .any(|line| line.starts_with("audio_track_") || line.starts_with("audio_wait")),
        "{text}"
    );
    let mut settings = AppSettings::default();
    settings.audio.track_devices = [
        Some("CABLE-A Input".to_owned()),
        None,
        Some("CABLE-C".to_owned()),
    ];
    settings.audio.wait_all_voices = true;
    let text = String::from_utf8(settings.serialized().unwrap()).unwrap();
    for line in [
        "audio_track_2 = CABLE-A Input",
        "audio_track_4 = CABLE-C",
        "audio_wait_all_voices = on",
    ] {
        assert!(text.lines().any(|written| written == line), "{text}");
    }
    assert!(!text.contains("audio_track_3"), "{text}");
    let read = parse_app_settings(&text).audio;
    assert_eq!(read.track_devices, settings.audio.track_devices);
    assert!(read.wait_all_voices && read.recording_tracks_on());
}

/// Older files still load: the second track's device becomes track 2's and
/// its voice source the other-language source, the old wait key is read,
/// and none of the old keys, nor `preload_trigger_map`, is written back.
#[test]
fn older_recording_and_playback_keys_still_load() {
    let old = "audio_second_track = on\naudio_device_2 = CABLE-B Input\n\
               audio_voice_source_2 = D:/japan.iso\naudio_dual_voice_wait = on\n\
               preload_trigger_map = off\n";
    let settings = parse_app_settings(old);
    assert_eq!(
        settings.audio.track_devices,
        [Some("CABLE-B Input".to_owned()), None, None]
    );
    assert_eq!(
        settings.audio.alternate_voice_source.as_deref(),
        Some(Path::new("D:/japan.iso"))
    );
    assert!(settings.audio.wait_all_voices);
    let text = String::from_utf8(settings.serialized().unwrap()).unwrap();
    for retired in [
        "audio_second_track",
        "audio_device_2",
        "audio_voice_source_2",
        "audio_dual_voice_wait",
        "preload_trigger_map",
    ] {
        assert!(!text.contains(retired), "{retired}: {text}");
    }

    // A second track that was off carries nothing over, and a new key wins.
    let settings = parse_app_settings(
        "audio_second_track = off\naudio_device_2 = CABLE-B Input\n\
         audio_voice_source_2 = D:/japan.iso\n",
    );
    assert_eq!(settings.audio.track_devices, [None, None, None]);
    assert_eq!(settings.audio.alternate_voice_source, None);
    let settings = parse_app_settings(
        "audio_second_track = on\naudio_device_2 = Old\naudio_track_2 = New\n\
         audio_alternate_voice_source = E:/other.iso\naudio_voice_source_2 = D:/japan.iso\n",
    );
    assert_eq!(settings.audio.track_devices[0].as_deref(), Some("New"));
    assert_eq!(
        settings.audio.alternate_voice_source.as_deref(),
        Some(Path::new("E:/other.iso"))
    );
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
