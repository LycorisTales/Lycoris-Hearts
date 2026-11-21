use super::*;

#[test]
fn movie_policy_is_limited_to_effective_usa_japanese_primary_and_optional_movie_six() {
    for (active, effective, expected) in [
        (AudioLanguage::English, AudioLanguage::English, false),
        (AudioLanguage::Japanese, AudioLanguage::Japanese, false),
        (AudioLanguage::Japanese, AudioLanguage::English, false),
        (AudioLanguage::English, AudioLanguage::Japanese, true),
    ] {
        let policy = PrimaryMoviePolicy::for_languages(active, effective);
        for id in 1..=10 {
            assert_eq!(policy.omits_movie(id), expected && id == 6);
        }
        assert_eq!(policy.notice().is_some(), expected);
    }
}

/// Only a whole other-language plan skips the USA attract movie; a mix
/// keeps the loaded game's movies.
#[test]
fn a_mix_keeps_the_usa_attract_movie() {
    let omit = PrimaryMoviePolicy::for_languages(AudioLanguage::English, AudioLanguage::Japanese);
    assert!(omit.for_plan(&Default::default()).omits_movie(6));
    for voice_mix in [VoiceMix::Mixed, VoiceMix::MixedInverse, VoiceMix::Custom] {
        let settings = crate::config::AudioSettings {
            voice_mix,
            ..Default::default()
        };
        let plan = voice_plan(&settings, AudioLanguage::English);
        assert!(!omit.for_plan(&plan).omits_movie(6), "{voice_mix:?}");
    }
}

struct DamagedEventSource<'a> {
    source: &'a dyn AssetSource,
    missing: bool,
}
impl AssetSource for DamagedEventSource<'_> {
    fn indices(&self) -> Vec<lycoris_core::DiskIndex> {
        self.source.indices()
    }
    fn size(&self, index: lycoris_core::DiskIndex) -> io::Result<u64> {
        if self.missing && index == lycoris_core::DiskIndex(188) {
            Err(io::Error::new(
                io::ErrorKind::NotFound,
                "required event source is absent",
            ))
        } else {
            self.source.size(index)
        }
    }
    fn read_range(
        &self,
        index: lycoris_core::DiskIndex,
        offset: u64,
        length: u64,
    ) -> io::Result<Vec<u8>> {
        let mut bytes = self.source.read_range(index, offset, length)?;
        if index == lycoris_core::DiskIndex(188) && !bytes.is_empty() {
            bytes[0] = b'X';
        }
        Ok(bytes)
    }
}

#[test]
fn disc_sources_validate_all_required_vocals_and_event_failures_before_route_selection()
-> io::Result<()> {
    let (Some(usa), Some(japan)) = (
        std::env::var_os("LYCORIS_USA_ISO"),
        std::env::var_os("LYCORIS_JAPAN_ISO"),
    ) else {
        eprintln!("skipped: set both USA and Japan source paths for complete language preflight");
        return Ok(());
    };
    let usa = PathBuf::from(usa);
    let japan = PathBuf::from(japan);
    for (active, alternate, language) in [
        (&usa, &japan, AudioLanguage::Japanese),
        (&japan, &usa, AudioLanguage::English),
    ] {
        let validated = validate_alternate_source(active, alternate)?;
        assert_eq!(validated.language, language);
        assert!(validated.coverage.complete());
        assert_eq!(validated.coverage.dialogue_aliases, 4214);
        assert_eq!(validated.coverage.battle_voice_aliases, 304);
        assert_eq!(validated.coverage.file_sound_aliases, 4809);
        assert_eq!(validated.coverage.event_vocal_banks, 5);
        assert_eq!(validated.coverage.event_vocal_programs, 10);
        assert_eq!(
            validate_alternate_source(active, alternate)?,
            validated,
            "same source revision reuses its verified result"
        );
        let settings = crate::config::AudioSettings {
            primary_language: Some(language),
            alternate_voice_source: Some(alternate.clone()),
            ..Default::default()
        };
        let resolved = resolve_primary_source(active, &settings)?;
        assert_eq!(resolved.effective, language);
        assert_eq!(
            resolved.primary_voice_source,
            Some(std::fs::canonicalize(alternate)?)
        );
        assert_eq!(resolved.movie_policy, validated.coverage.movie_policy);
        assert_eq!(
            resolved.movie_policy.omits_movie(6),
            language == AudioLanguage::Japanese
        );
        // Language choices alone open no recording track; a track with a
        // device takes the same validated source.
        assert!(
            recording_voices(&settings, resolved.active, resolved.alternate.as_ref()).is_none()
        );
        let tracks = crate::config::AudioSettings {
            track_devices: [Some("CABLE-A".to_owned()), None, None],
            ..settings.clone()
        };
        let recording = recording_voices(&tracks, resolved.active, resolved.alternate.as_ref())
            .expect("both languages are available");
        assert_eq!(recording.source, std::fs::canonicalize(alternate)?);
        assert_eq!(recording.lanes(), [true, false, false]);
        assert_eq!(
            recording.plans[0].as_ref().map(|plan| plan.any_other()),
            Some(resolved.active == AudioLanguage::English)
        );
        assert!(
            validate_alternate_source(active, active).is_err(),
            "metadata rejects a same-language source"
        );
        let active_source = open_base_source(active, DEFAULT_READ_LIMIT)?;
        let alternate_source = open_base_source(alternate, DEFAULT_READ_LIMIT)?;
        let active_index = SoundIndex::load(
            active_source.as_ref(),
            crate::audio_assets::SOUND_INDEX_LIMIT,
        )?;
        let alternate_index = SoundIndex::load(
            alternate_source.as_ref(),
            crate::audio_assets::SOUND_INDEX_LIMIT,
        )?;
        let kind = SOUND_KINDS.iter().find(|kind| kind.kind == 3).unwrap();
        let required = live_aliases(alternate_source.as_ref(), &alternate_index, kind)?;
        let (&alias, range) = required.first_key_value().unwrap();
        let mut bytes = alternate_source.read_range(
            lycoris_core::DiskIndex(kind.disk),
            range.start,
            range.end - range.start,
        )?;
        let container = Seqw::parse(&bytes)?;
        let zone = container.zones(container.instruments()[0].index)?[0];
        let pointer = zone.offset + 0x10;
        bytes[pointer..pointer + 4].copy_from_slice(&u32::MAX.to_le_bytes());
        assert!(
            validate_spoken_container(&bytes, kind.kind, alias).is_err(),
            "a parseable vocal container with an invalid sample pointer fails preflight"
        );
        for missing in [true, false] {
            let damaged = DamagedEventSource {
                source: alternate_source.as_ref(),
                missing,
            };
            assert!(
                validate_event_vocals(
                    active_source.as_ref(),
                    &active_index,
                    &damaged,
                    &alternate_index,
                    &mut AudioLanguageCoverage::default()
                )
                .is_err(),
                "missing/corrupt selective vocal assets are rejected in preparation"
            );
        }
        let mut missing = settings.clone();
        missing.alternate_voice_source =
            Some(PathBuf::from("audio-language-test-missing-source.iso"));
        let fallback = resolve_primary_source(active, &missing)?;
        assert_eq!(fallback.configured, language);
        assert_eq!(fallback.effective, fallback.active);
        assert!(fallback.primary_voice_source.is_none());
        assert_eq!(
            fallback.movie_policy,
            PrimaryMoviePolicy::ActiveSource,
            "whole fallback retains native title behavior"
        );
        assert_eq!(
            missing.primary_language,
            Some(language),
            "fallback never clears the saved preference"
        );
    }
    Ok(())
}

/// Voice Language's mixes, and Custom.
#[test]
fn each_choice_gives_every_speaker_a_language() {
    use crate::config::AudioSettings;
    use AudioLanguage::{English, Japanese};
    let cast = lycoris_formats::voice_cast::cast();
    let at = |name: &str| cast.row_named(name).unwrap();
    let with = |mix: VoiceMix| AudioSettings {
        voice_mix: mix,
        ..AudioSettings::default()
    };

    // One language: everyone, the rest included; the default is the game's.
    let (rows, rest) = cast_languages(&with(VoiceMix::Whole), Japanese);
    assert!(rows.iter().all(|language| *language == Japanese) && rest == Japanese);

    // Mixed: humans English, non-humans and Genius Japanese, the rest English.
    let (rows, rest) = cast_languages(&with(VoiceMix::Mixed), English);
    assert_eq!(
        (rows[at("Jack")], rows[at("Zane")], rows[at("Genius")], rest),
        (English, Japanese, Japanese, English)
    );
    assert_eq!(
        (rows[at("Lucian")], rows[at("Aphelion")]),
        (English, Japanese)
    );
    assert_eq!(
        (rows[at("Male Knight")], rows[at("Blood orc")]),
        (English, Japanese)
    );
    // Mixed-Inverse: the opposite on every count.
    let (inverse, rest) = cast_languages(&with(VoiceMix::MixedInverse), English);
    assert!(rows.iter().zip(&inverse).all(|(a, b)| a != b));
    assert_eq!(rest, Japanese);

    // Custom: the named rows Japanese, the others English; the rest keep the
    // game's own voices.
    let mut custom = with(VoiceMix::Custom);
    custom.voice_custom_japanese.insert("Ganz".to_owned());
    for active in [English, Japanese] {
        let (rows, rest) = cast_languages(&custom, active);
        assert_eq!(
            (rows[at("Jack")], rows[at("Ganz")], rest),
            (English, Japanese, active)
        );
    }
}

/// A speaker takes the other source exactly when their language is not the
/// loaded game's own.
#[test]
fn the_plan_sends_the_other_language_to_the_other_source() {
    use crate::config::AudioSettings;
    let cast = lycoris_formats::voice_cast::cast();
    let jack = cast.rows()[cast.row_named("Jack").unwrap()].characters[0];
    let zane = cast.rows()[cast.row_named("Zane").unwrap()].characters[0];
    let mixed = AudioSettings {
        voice_mix: VoiceMix::Mixed,
        ..AudioSettings::default()
    };
    // A USA game: Zane's Japanese comes from the other disc.
    let plan = voice_plan(&mixed, AudioLanguage::English);
    assert!(!plan.uses_other(1, jack.into()) && plan.uses_other(1, zane.into()));
    assert!(
        !plan.uses_other(3, 30201025),
        "an unlabelled line stays English"
    );
    // Ridley's chants are Japanese in Mixed, English in Mixed-Inverse.
    const CHANT: u32 = 90401005;
    assert!(plan.uses_other(3, CHANT));
    let inverse = AudioSettings {
        voice_mix: VoiceMix::MixedInverse,
        ..AudioSettings::default()
    };
    assert!(!voice_plan(&inverse, AudioLanguage::English).uses_other(3, CHANT));
    // An UNDUB game speaks Japanese itself: Jack's English is the other disc's.
    let plan = voice_plan(&mixed, AudioLanguage::Japanese);
    assert!(plan.uses_other(1, jack.into()) && !plan.uses_other(1, zane.into()));
    assert!(!plan.uses_other(3, CHANT));
    // Nothing to fetch when everyone speaks the game's own language.
    let whole = AudioSettings::default();
    assert!(!voice_plan(&whole, AudioLanguage::English).any_other());
}

/// Custom's shortcuts set only the rows they name, and count Genius with
/// the humans.
#[test]
fn custom_shortcuts_set_the_rows_they_name() {
    use crate::settings_screens::VoiceShortcut;
    let cast = lycoris_formats::voice_cast::cast();
    let mut japanese = std::collections::BTreeSet::new();
    VoiceShortcut::NonhumansJapanese.apply(&mut japanese);
    assert!(japanese.contains("Zane") && japanese.contains("Blood orc"));
    assert!(!japanese.contains("Jack") && !japanese.contains("Genius"));
    assert!(
        !japanese.contains("Lucian"),
        "Aphelion's human form is a human"
    );
    VoiceShortcut::HumansJapanese.apply(&mut japanese);
    assert_eq!(japanese.len(), cast.rows().len());
    VoiceShortcut::HumansEnglish.apply(&mut japanese);
    assert!(japanese.contains("Zane") && !japanese.contains("Genius"));
    VoiceShortcut::AllEnglish.apply(&mut japanese);
    assert!(japanese.is_empty());
    VoiceShortcut::AllJapanese.apply(&mut japanese);
    assert_eq!(japanese.len(), cast.rows().len());
}
