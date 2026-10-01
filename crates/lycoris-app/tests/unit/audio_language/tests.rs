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
fn retail_sources_validate_all_required_vocals_and_event_failures_before_route_selection()
-> io::Result<()> {
    let (Some(usa), Some(japan)) = (
        std::env::var_os("LYCORIS_USA_ISO"),
        std::env::var_os("LYCORIS_JAPAN_ISO"),
    ) else {
        eprintln!("skipped: set both supplied retail source paths for complete language preflight");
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
        assert!(settings.voice_source_2.is_none() && !settings.dual_voice_wait);
        assert!(
            validate_alternate_source(active, active).is_err(),
            "metadata rejects a same-language source"
        );
        let active_source = open_source(active, DEFAULT_READ_LIMIT)?;
        let alternate_source = open_source(alternate, DEFAULT_READ_LIMIT)?;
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
