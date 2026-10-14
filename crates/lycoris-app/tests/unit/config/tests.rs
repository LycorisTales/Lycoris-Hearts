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
fn audio_defaults_to_on_with_no_tables_and_a_named_consequence() {
    let audio = AudioSettings::default();
    assert!(
        audio.enabled,
        "the console plays sound, so ordinary playback starts with audio on"
    );
    assert!(!audio.mute);
    assert!((audio.volume - 1.0).abs() < f32::EPSILON);
    assert_eq!(audio.tables, None);
    assert_eq!(audio.tables_line(), TABLES_UNSET_LINE);
    assert_eq!(
        audio.device, None,
        "no device chosen is the host default, the only behaviour this port had"
    );
}

/// `audio_device` round-trips through the persisted grammar, and an empty
/// value is the system default rather than a device named "".
#[test]
fn the_audio_device_setting_round_trips_and_empty_is_the_system_default() {
    let chosen = "Test Audio Output";
    assert_eq!(
        parse_app_settings(&format!("audio_device = {chosen}"))
            .audio
            .device
            .as_deref(),
        Some(chosen)
    );
    assert_eq!(parse_app_settings("audio_device =").audio.device, None);
    assert_eq!(parse_app_settings("audio_volume = 1").audio.device, None);
    // A name with spaces and parentheses survives the `key = value` split
    // and its trim, which is what a Windows endpoint name looks like.
    assert_eq!(
        parse_app_settings("audio_device =   Speakers (Realtek(R) Audio)  ")
            .audio
            .device
            .as_deref(),
        Some("Speakers (Realtek(R) Audio)")
    );
}

#[test]
fn accuracy_preview_requires_an_explicit_setting() {
    assert!(!AppSettings::default().accuracy_preview);
    assert!(!parse_app_settings("").accuracy_preview);
    assert!(parse_app_settings("accuracy_preview = on").accuracy_preview);
    assert!(!parse_app_settings("accuracy_preview = off").accuracy_preview);
}

/// Starting a map-triggered event on its own map is what the console does,
/// so the viewer's default is on and the file can only turn it off.
#[test]
fn the_trigger_map_preload_defaults_to_on_and_round_trips() {
    assert!(AppSettings::default().preload_trigger_map);
    assert!(parse_app_settings("").preload_trigger_map);
    assert!(!parse_app_settings("preload_trigger_map = off").preload_trigger_map);
    assert!(parse_app_settings("preload_trigger_map = on").preload_trigger_map);
    // An unreadable value leaves the console's own behaviour in place.
    assert!(parse_app_settings("preload_trigger_map = maybe").preload_trigger_map);
}

#[test]
fn depth_of_field_defaults_to_on_and_round_trips() {
    assert_eq!(DepthOfFieldSetting::default(), DepthOfFieldSetting::On);
    assert!(DepthOfFieldSetting::default().enabled());
    assert_eq!(DepthOfFieldSetting::On.setting(), "on");
    assert_eq!(DepthOfFieldSetting::Off.setting(), "off");
    assert_eq!(
        parse_app_settings("depth_of_field = off").depth_of_field,
        DepthOfFieldSetting::Off
    );
    assert!(
        !parse_app_settings("depth_of_field = off")
            .depth_of_field
            .enabled()
    );
    assert_eq!(
        parse_app_settings("depth_of_field = on").depth_of_field,
        DepthOfFieldSetting::On
    );
    // An unreadable value keeps enhanced depth of field enabled by default.
    assert_eq!(
        parse_app_settings("depth_of_field = maybe").depth_of_field,
        DepthOfFieldSetting::On
    );
    assert_eq!(
        parse_app_settings("").depth_of_field,
        DepthOfFieldSetting::On
    );
}

#[test]
fn settings_round_trip_through_the_key_value_grammar() {
    let text = "audio_enabled = false\naudio_mute = true\naudio_volume = 0.25\naudio_table_0 = \
                    C:/tables/pass1.bin\naudio_table_1 = C:/tables/idct.bin\naudio_table_2 = \
                    C:/tables/pass3.bin\n";
    let audio = parse_settings(text);
    assert!(!audio.enabled);
    assert!(audio.mute);
    assert!((audio.volume - 0.25).abs() < 1e-6);
    assert_eq!(
        audio.tables,
        Some([
            PathBuf::from("C:/tables/pass1.bin"),
            PathBuf::from("C:/tables/idct.bin"),
            PathBuf::from("C:/tables/pass3.bin"),
        ])
    );
}

#[test]
fn texture_filter_defaults_to_bilinear_and_parses_both_modes() {
    assert_eq!(
        parse_app_settings("").texture_filter,
        crate::materials::TextureFilter::Bilinear
    );
    assert_eq!(
        parse_app_settings("texture_filter = nearest\n").texture_filter,
        crate::materials::TextureFilter::Nearest
    );
    assert_eq!(
        parse_app_settings("texture_filter = bilinear\n").texture_filter,
        crate::materials::TextureFilter::Bilinear
    );
    assert_eq!(
        parse_app_settings("texture_filter = invalid\n").texture_filter,
        crate::materials::TextureFilter::Bilinear,
        "a malformed preference keeps the documented default"
    );
    for filter in [
        crate::materials::TextureFilter::Bilinear,
        crate::materials::TextureFilter::Nearest,
    ] {
        let text = format!("texture_filter = {}\n", filter.setting());
        assert_eq!(parse_app_settings(&text).texture_filter, filter);
    }
}

#[test]
fn the_message_font_defaults_to_the_games_own_glyphs_and_round_trips() {
    use lycoris_render::font_glyphs::MessageFont;
    assert_eq!(
        parse_app_settings("").message_font.mode,
        MessageFont::GameGlyphs,
        "disc file 26's own tiles are the default and the console's picture"
    );
    for mode in MessageFont::ALL {
        let text = format!("message_font = {}\n", mode.setting());
        assert_eq!(parse_app_settings(&text).message_font.mode, mode);
    }
    assert_eq!(
        parse_app_settings("message_font = invalid\n")
            .message_font
            .mode,
        MessageFont::GameGlyphs,
        "a malformed preference keeps the default raster"
    );
    let parsed = parse_app_settings("message_font = tekton-pro\nmessage_font_file = C:/f.otf\n");
    assert_eq!(parsed.message_font.mode, MessageFont::TektonPro);
    assert_eq!(
        parsed.message_font.path.as_deref(),
        Some(std::path::Path::new("C:/f.otf"))
    );
    // No cut named is the fit's own pick, resolved at load; an unreadable
    // one keeps that rather than half-applying.
    assert_eq!(parsed.message_font.cut, None);
    for cut in lycoris_render::font_glyphs::TektonCut::ALL {
        let text = format!("message_font_cut = {}\n", cut.setting());
        assert_eq!(parse_app_settings(&text).message_font.cut, Some(cut));
    }
    assert_eq!(
        parse_app_settings("message_font_cut = ultra\n")
            .message_font
            .cut,
        None
    );
    // The supersample is rounded to the powers of two the rasteriser can
    // divide its internal grid by, and zero means the default.
    assert_eq!(parse_app_settings("").message_font.cell_scale, 0);
    for (text, want) in [("1", 1u32), ("2", 2), ("3", 2), ("4", 4), ("99", 8)] {
        let parsed = parse_app_settings(&format!("message_font_scale = {text}\n"));
        assert_eq!(parsed.message_font.cell_scale, want, "scale {text}");
    }
}

#[test]
fn texture_filtering_defaults_to_console_and_round_trips_every_mode() {
    use crate::materials::{Anisotropy, TextureFiltering};
    assert_eq!(
        parse_app_settings("").texture_filtering,
        TextureFiltering::Console,
        "the console's own TEX1 MXL = 0 sampling is the default"
    );
    for mode in TextureFiltering::ALL {
        let text = format!(
            "texture_filtering = {}
",
            mode.setting()
        );
        assert_eq!(parse_app_settings(&text).texture_filtering, mode);
    }
    assert_eq!(
        parse_app_settings(
            "texture_filtering = invalid
"
        )
        .texture_filtering,
        TextureFiltering::Console,
        "a malformed preference keeps the console's sampling"
    );
    assert_eq!(
        parse_app_settings(
            "texture_filtering = anisotropic6
"
        )
        .texture_filtering,
        TextureFiltering::Console,
        "a ratio no sampler offers is refused, not rounded"
    );
    for spelling in ["Anisotropic 8", "aniso-8", "anisotropic:8", "ANISOTROPIC8"] {
        let text = format!(
            "texture_filtering = {spelling}
"
        );
        assert_eq!(
            parse_app_settings(&text).texture_filtering,
            TextureFiltering::Anisotropic(Anisotropy::X8),
            "{spelling}"
        );
    }
    assert_eq!(
        parse_app_settings(
            "texture_filtering = anisotropic
"
        )
        .texture_filtering,
        TextureFiltering::Anisotropic(Anisotropy::X16)
    );
    assert_eq!(
        parse_app_settings(
            "texture_filtering = trilinear
"
        )
        .texture_filtering,
        TextureFiltering::Mipmapped
    );
}

#[test]
fn movie_decoder_defaults_to_ffmpeg_on_path_and_accepts_an_explicit_file() {
    assert_eq!(
        parse_app_settings("").movie_decoder,
        MovieDecoderSetting::SearchPath("ffmpeg".to_owned())
    );
    assert_eq!(
        parse_app_settings("movie_decoder_path_name = ffmpeg\n").movie_decoder,
        MovieDecoderSetting::SearchPath("ffmpeg".to_owned())
    );
    assert_eq!(
        parse_app_settings("movie_decoder_executable = C:/tools/ffmpeg.exe\n").movie_decoder,
        MovieDecoderSetting::Explicit(PathBuf::from("C:/tools/ffmpeg.exe"))
    );
}

#[test]
fn a_partial_or_malformed_settings_file_keeps_the_defaults() {
    // Only two of the three tables: not a usable set.
    let audio = parse_settings("audio_table_0 = a\naudio_table_2 = c\n");
    assert_eq!(audio.tables, None);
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
fn an_absent_table_file_is_unreadable_and_never_verified() {
    let missing = PathBuf::from("this-path-does-not-exist-lycoris-table.bin");
    let status = verify_tables(&[missing.clone(), missing.clone(), missing]);
    assert!(!status.verified());
    assert!(
        status
            .checks
            .iter()
            .all(|check| matches!(check, TableCheck::Unreadable { .. })),
        "{:?}",
        status.checks
    );
    assert!(
        status.line.contains("verification failed"),
        "{}",
        status.line
    );
    assert!(
        status
            .line
            .contains("tables will be requested from the selected game source"),
        "the consequence is stated: {}",
        status.line
    );
}

#[test]
fn configured_payload_identities_match_the_decoder_requirements() {
    // `audio_assets::read_sac_tables` reads exactly these lengths, in this
    // order, with a SHA-256 digest identifying each supported payload.
    assert_eq!(SAC_TABLES[0].bytes, 4400);
    assert_eq!(SAC_TABLES[1].bytes, 4144);
    assert_eq!(SAC_TABLES[2].bytes, 2208);
    for identity in SAC_TABLES {
        assert_eq!(identity.sha256.len(), 64, "{}", identity.label);
        assert!(
            identity.sha256.chars().all(|c| c.is_ascii_hexdigit()),
            "{}",
            identity.label
        );
    }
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
