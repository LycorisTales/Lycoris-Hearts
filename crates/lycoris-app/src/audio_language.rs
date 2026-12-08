//! Primary spoken-audio preferences and validation. Recording uses its own source.

use lycoris_core::GameBuild;
use lycoris_formats::{
    build,
    seqw::{SOUND_KINDS, Seqw, SoundIndex},
    source::{AssetSource, DEFAULT_READ_LIMIT, open_base_source},
};
use std::{
    collections::{BTreeMap, HashMap},
    io,
    path::{Path, PathBuf},
    sync::{Mutex, OnceLock},
};

type ValidationKey = (
    lycoris_formats::revision::SourceRevision,
    lycoris_formats::revision::SourceRevision,
);
static VALIDATED: OnceLock<Mutex<HashMap<ValidationKey, ValidatedAudioSource>>> = OnceLock::new();

/// Event IDs 37..40 select these crowd-vocal programs.
pub const EVENT_VOCAL_PROGRAMS: [u16; 4] = [4133, 4134, 4135, 4136];
pub const EVENT_VOCAL_BANKS: [u32; 5] = [515060, 654040, 658040, 658060, 658070];
/// Bytes one sound container may reach in validation.
const BANK_LIMIT: u64 = 64 * 1024 * 1024;
/// Bytes the sound index may reach.
const SOUND_INDEX_LIMIT: u64 = 8 * 1024 * 1024;

/// Language identified from the supplied game's own release metadata.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AudioLanguage {
    English,
    Japanese,
}

/// Coverage for admitted game movie requests. The USA-exclusive attract
/// montage has an inseparable, unmapped foreground and no Japanese asset;
/// omitting that optional request avoids inventing a translated soundtrack.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum PrimaryMoviePolicy {
    #[default]
    ActiveSource,
    OmitUsaAttract,
}

impl PrimaryMoviePolicy {
    pub const fn for_languages(active: AudioLanguage, effective: AudioLanguage) -> Self {
        match (active, effective) {
            (AudioLanguage::English, AudioLanguage::Japanese) => Self::OmitUsaAttract,
            _ => Self::ActiveSource,
        }
    }

    pub const fn omits_movie(self, movie_id: u16) -> bool {
        matches!(self, Self::OmitUsaAttract) && movie_id == 6
    }

    /// The policy for a session whose voices `plan` routes: a mix keeps the
    /// loaded game's movies, so only a plan with every voice on the other
    /// source keeps `self`.
    pub fn for_plan(self, plan: &lycoris_formats::voice_cast::VoicePlan) -> Self {
        if plan.all_other() {
            self
        } else {
            Self::ActiveSource
        }
    }

    pub const fn status(self) -> &'static str {
        match self {
            Self::ActiveSource => "active game movie soundtracks",
            Self::OmitUsaAttract => {
                "the optional USA-only title attract montage is omitted; gameplay movies and active music remain unchanged"
            }
        }
    }

    pub const fn notice(self) -> Option<&'static str> {
        match self {
            Self::ActiveSource => None,
            Self::OmitUsaAttract => Some("Japanese audio skips the USA-only title-attract movie."),
        }
    }
}

/// Spoken-asset coverage, separate from merely identifying a source region.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct AudioLanguageCoverage {
    pub dialogue_aliases: usize,
    pub battle_voice_aliases: usize,
    pub file_sound_aliases: usize,
    pub event_vocal_banks: usize,
    pub event_vocal_programs: usize,
    pub movie_policy: PrimaryMoviePolicy,
    pub unresolved: Vec<String>,
}

impl AudioLanguageCoverage {
    pub fn complete(&self) -> bool {
        self.unresolved.is_empty()
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ValidatedAudioSource {
    pub path: PathBuf,
    pub build: GameBuild,
    pub language: AudioLanguage,
    pub coverage: AudioLanguageCoverage,
}

/// Configured language is preserved even when the source cannot be used. A
/// single whole-source fallback is selected before opening a playback session.
#[derive(Clone, Debug)]
pub struct ResolvedAudioLanguage {
    pub active: AudioLanguage,
    pub configured: AudioLanguage,
    pub effective: AudioLanguage,
    pub primary_voice_source: Option<PathBuf>,
    /// Which speakers take `primary_voice_source`.
    pub plan: lycoris_formats::voice_cast::VoicePlan,
    pub movie_policy: PrimaryMoviePolicy,
    pub alternate: Option<ValidatedAudioSource>,
    pub status: String,
}

/// Reads the base disc, never the mods layer: a mod must not change which
/// voice language the game is identified as.
pub fn identify_language(path: &Path) -> io::Result<AudioLanguage> {
    let source = open_base_source(path, DEFAULT_READ_LIMIT)?;
    let identity = build::identify(source.as_ref())?;
    voice_language(source.as_ref(), identity.build).ok_or_else(|| io::Error::new(
        io::ErrorKind::Unsupported,
        format!("Audio Language supports the English and Japanese releases; this source identifies as {}", identity.product_code),
    ))
}

/// Story lines the USA release ships as one shared silent body, 30,720 bytes
/// long, where the Japanese release has speech of other lengths.
const UNVOICED_IN_ENGLISH: [u32; 8] = [
    30201025, 31003023, 31101001, 31101002, 31401031, 31601007, 40102028, 60101012,
];
const ENGLISH_SILENT_BYTES: u64 = 30_720;

/// The language of the voices a source carries. The Japanese release speaks
/// Japanese. A USA build speaks English unless its story voices are the
/// Japanese release's (an UNDUB romhack: the USA game with the Japanese voice
/// files): the lines the USA release leaves silent are then spoken, which
/// their lengths in the sound index show without reading a body. Only the
/// voice language follows; the game is still the USA release.
pub fn voice_language(source: &dyn AssetSource, build: GameBuild) -> Option<AudioLanguage> {
    let language = AudioLanguage::from_build(build)?;
    if language == AudioLanguage::Japanese {
        return Some(language);
    }
    let silent = || -> io::Result<usize> {
        let index = SoundIndex::load(source, SOUND_INDEX_LIMIT)?;
        let Some(kind) = SOUND_KINDS.iter().find(|kind| kind.kind == 3) else {
            return Ok(UNVOICED_IN_ENGLISH.len());
        };
        let table = index.table(kind)?;
        let bytes = source.size(table.disk())?;
        let mut silent = 0;
        for alias in UNVOICED_IN_ENGLISH {
            let length = table
                .slot_of(alias)
                .ok()
                .and_then(|slot| table.span(slot, bytes).ok().flatten())
                .map(|range| range.end - range.start);
            if length == Some(ENGLISH_SILENT_BYTES) {
                silent += 1;
            }
        }
        Ok(silent)
    };
    match silent() {
        // Nearly all spoken: the Japanese voices. A source that cannot be
        // read here keeps its build's language.
        Ok(silent) if silent <= UNVOICED_IN_ENGLISH.len() / 4 => Some(AudioLanguage::Japanese),
        _ => Some(language),
    }
}

/// Voice Language's choice beyond one whole language.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum VoiceMix {
    /// Everyone speaks the chosen language.
    #[default]
    Whole,
    /// Humans English, non-humans Japanese.
    Mixed,
    /// The opposite: humans Japanese, non-humans English.
    MixedInverse,
    /// Each speaker as the player set them.
    Custom,
}

impl VoiceMix {
    pub fn parse(value: &str) -> Option<Self> {
        match value.trim().to_ascii_lowercase().as_str() {
            "whole" => Some(Self::Whole),
            "mixed" => Some(Self::Mixed),
            "mixed_inverse" => Some(Self::MixedInverse),
            "custom" => Some(Self::Custom),
            _ => None,
        }
    }

    pub const fn setting(self) -> &'static str {
        match self {
            Self::Whole => "whole",
            Self::Mixed => "mixed",
            Self::MixedInverse => "mixed_inverse",
            Self::Custom => "custom",
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::Whole => "one language",
            Self::Mixed => "Mixed",
            Self::MixedInverse => "Mixed-Inverse",
            Self::Custom => "Custom",
        }
    }
}

/// Custom's groups in the settings file, as its shortcuts count them
/// (Genius with the humans).
const CUSTOM_GROUPS: [(&str, fn(&lycoris_formats::voice_cast::CastRow) -> bool); 4] = [
    ("", |_| false),
    ("all", |_| true),
    ("humans", |row| row.human),
    ("nonhumans", |row| !row.human),
];

/// Custom's Japanese speakers as a settings value: the group they are
/// closest to, then `-Name` for each of its speakers set to English and
/// `+Name` for each other speaker set to Japanese, e.g. `humans|-Genius`.
/// With no group the names are plain (`Ganz|Jack`); nobody is empty.
pub fn custom_voices_setting(japanese: &std::collections::BTreeSet<String>) -> String {
    let rows = lycoris_formats::voice_cast::cast().rows();
    let (group, changes) = CUSTOM_GROUPS
        .iter()
        .map(|(group, member)| {
            let mut english = Vec::new();
            let mut added = Vec::new();
            for row in rows {
                match (member(row), japanese.contains(row.name)) {
                    (true, false) => english.push(row.name),
                    (false, true) => added.push(row.name),
                    _ => {}
                }
            }
            english.sort_unstable();
            added.sort_unstable();
            let changes: Vec<String> = if group.is_empty() {
                added.iter().map(|name| (*name).to_owned()).collect()
            } else {
                english
                    .iter()
                    .map(|name| format!("-{name}"))
                    .chain(added.iter().map(|name| format!("+{name}")))
                    .collect()
            };
            (*group, changes)
        })
        .min_by_key(|(_, changes)| changes.len())
        .unwrap_or_default();
    std::iter::once(group)
        .filter(|group| !group.is_empty())
        .chain(changes.iter().map(String::as_str))
        .collect::<Vec<_>>()
        .join("|")
}

/// Reads [`custom_voices_setting`]'s value, items in order: a group sets
/// its speakers Japanese, `Name` or `+Name` one speaker Japanese, `-Name`
/// one English. Names match the cast ignoring case; others are skipped.
pub fn parse_custom_voices(value: &str) -> std::collections::BTreeSet<String> {
    let cast = lycoris_formats::voice_cast::cast();
    let mut japanese = std::collections::BTreeSet::new();
    for item in value
        .split('|')
        .map(str::trim)
        .filter(|item| !item.is_empty())
    {
        if let Some((_, member)) = CUSTOM_GROUPS
            .iter()
            .find(|(group, _)| !group.is_empty() && group.eq_ignore_ascii_case(item))
        {
            japanese.extend(
                cast.rows()
                    .iter()
                    .filter(|row| member(row))
                    .map(|row| row.name.to_owned()),
            );
            continue;
        }
        let (name, to_japanese) = match item.strip_prefix('-') {
            Some(name) => (name, false),
            None => (item.strip_prefix('+').unwrap_or(item), true),
        };
        let Some(name) = cast.canonical_speaker(name) else {
            continue;
        };
        if to_japanese {
            japanese.insert(name.to_owned());
        } else {
            japanese.remove(name);
        }
    }
    japanese
}

/// The language each voice cast row speaks under `settings`, and the
/// language of voices with no row, on a game whose own voices are `active`.
///
/// - One language: everyone, the rest included.
/// - Mixed: humans English, non-humans and Genius Japanese; the rest
///   English. Mixed-Inverse is the opposite on every count.
/// - Custom: a row is Japanese when the player set it so, else English; the
///   rest keep the game's own voices.
pub fn cast_languages(
    settings: &crate::config::AudioSettings,
    active: AudioLanguage,
) -> (Vec<AudioLanguage>, AudioLanguage) {
    use AudioLanguage::{English, Japanese};
    let cast = lycoris_formats::voice_cast::cast();
    let rows = cast.rows();
    let each = |pick: &dyn Fn(usize) -> AudioLanguage| (0..rows.len()).map(pick).collect();
    match settings.voice_mix {
        VoiceMix::Whole => {
            let language = settings.primary_language.unwrap_or(active);
            (vec![language; rows.len()], language)
        }
        VoiceMix::Mixed => (
            each(&|row| {
                if cast.mixed_human(row) {
                    English
                } else {
                    Japanese
                }
            }),
            English,
        ),
        VoiceMix::MixedInverse => (
            each(&|row| {
                if cast.mixed_human(row) {
                    Japanese
                } else {
                    English
                }
            }),
            Japanese,
        ),
        VoiceMix::Custom => (
            each(&|row| {
                if settings.voice_custom_japanese.contains(rows[row].name) {
                    Japanese
                } else {
                    English
                }
            }),
            active,
        ),
    }
}

/// [`cast_languages`] as the plan a session routes by: a speaker takes the
/// other source when their language is not the game's own. In the mixes, the
/// lines the cast flips take the other source from their speaker.
pub fn voice_plan(
    settings: &crate::config::AudioSettings,
    active: AudioLanguage,
) -> lycoris_formats::voice_cast::VoicePlan {
    let (rows, rest) = cast_languages(settings, active);
    let plan =
        lycoris_formats::voice_cast::VoicePlan::new(|row| rows[row] != active, rest != active);
    match settings.voice_mix {
        VoiceMix::Mixed | VoiceMix::MixedInverse => plan.with_mix_flips(),
        VoiceMix::Whole | VoiceMix::Custom => plan,
    }
}

/// The voices a recording track after the main one carries.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TrackMix {
    Japanese,
    Mixed,
    MixedInverse,
}

impl TrackMix {
    /// Tracks 2, 3 and 4, in order.
    pub const ALL: [Self; 3] = [Self::Japanese, Self::Mixed, Self::MixedInverse];

    pub const fn label(self) -> &'static str {
        match self {
            Self::Japanese => "Japanese",
            Self::Mixed => "Mixed",
            Self::MixedInverse => "Mixed-Inverse",
        }
    }

    /// The plan this track routes by on a game whose own voices are
    /// `active`, the same speakers Voice Language gives the mix.
    pub fn plan(self, active: AudioLanguage) -> lycoris_formats::voice_cast::VoicePlan {
        let settings = crate::config::AudioSettings {
            primary_language: Some(AudioLanguage::Japanese),
            voice_mix: match self {
                Self::Japanese => VoiceMix::Whole,
                Self::Mixed => VoiceMix::Mixed,
                Self::MixedInverse => VoiceMix::MixedInverse,
            },
            ..Default::default()
        };
        voice_plan(&settings, active)
    }
}

/// The recording tracks' voices for one session: the other language's
/// source and, for each track that is on, which speakers take it.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct RecordingVoices {
    pub source: PathBuf,
    pub plans: [Option<lycoris_formats::voice_cast::VoicePlan>; 3],
}

impl RecordingVoices {
    /// Which tracks are on.
    pub fn lanes(&self) -> [bool; 3] {
        self.plans.each_ref().map(Option::is_some)
    }
}

/// The tracks a session opens: those with a device, and only while the
/// other language's source is validated and complete.
pub fn recording_voices(
    settings: &crate::config::AudioSettings,
    active: AudioLanguage,
    alternate: Option<&ValidatedAudioSource>,
) -> Option<RecordingVoices> {
    let source = alternate.filter(|source| source.coverage.complete())?;
    let plans = std::array::from_fn(|track| {
        settings.track_devices[track]
            .is_some()
            .then(|| TrackMix::ALL[track].plan(active))
    });
    let voices = RecordingVoices {
        source: source.path.clone(),
        plans,
    };
    voices.lanes().contains(&true).then_some(voices)
}

/// Preparation-only policy for a captured request's primary route. Replay and
/// listening use the same source; newer preferences cannot alter the game's waits.
pub fn policy_for_primary_source(
    active: &Path,
    primary: Option<&Path>,
    plan: &lycoris_formats::voice_cast::VoicePlan,
) -> io::Result<PrimaryMoviePolicy> {
    let Some(primary) = primary else {
        return Ok(PrimaryMoviePolicy::ActiveSource);
    };
    let validated = validate_alternate_source(active, primary)?;
    if !validated.coverage.complete() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            validated.coverage.unresolved.join("; "),
        ));
    }
    Ok(validated.coverage.movie_policy.for_plan(plan))
}

/// Validate metadata, every required alias, bounded SEQW containers and body
/// extents. File names are never language evidence. Run this on a preparation
/// worker; source access is deliberately absent from draw/audio callbacks.
pub fn validate_alternate_source(
    active: &Path,
    alternate: &Path,
) -> io::Result<ValidatedAudioSource> {
    // Base discs: identity and voice language come from the discs as
    // released, whatever mods are installed for the loaded game.
    let active_source = open_base_source(active, DEFAULT_READ_LIMIT)?;
    let alternate_source = open_base_source(alternate, DEFAULT_READ_LIMIT)?;
    let revision = (active_source.revision()?, alternate_source.revision()?);
    // All full scans are preparation work. Serialize duplicate in-flight
    // validation, then reuse the verified pair until either revision changes.
    let mut cache = VALIDATED
        .get_or_init(Mutex::default)
        .lock()
        .map_err(|_| io::Error::other("Audio Language validation cache was poisoned"))?;
    if let Some(validated) = cache.get(&revision) {
        return Ok(validated.clone());
    }
    let active_identity = build::identify(active_source.as_ref())?;
    let alternate_identity = build::identify(alternate_source.as_ref())?;
    let active_language = voice_language(active_source.as_ref(), active_identity.build)
        .ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::Unsupported,
                "The active game's audio language is unsupported",
            )
        })?;
    let language =
        voice_language(alternate_source.as_ref(), alternate_identity.build).ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::Unsupported,
                "The supplied source is not a supported English or Japanese release of the game",
            )
        })?;
    if active_language == language {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!(
                "The supplied source is also {}; supply the other-language game",
                language.label()
            ),
        ));
    }
    let active_index = SoundIndex::load(active_source.as_ref(), SOUND_INDEX_LIMIT)?;
    let alternate_index = SoundIndex::load(alternate_source.as_ref(), SOUND_INDEX_LIMIT)?;
    let mut coverage = AudioLanguageCoverage::default();
    for kind in SOUND_KINDS.iter().filter(|kind| kind.kind <= 4) {
        let expected = live_aliases(active_source.as_ref(), &active_index, kind)?;
        let supplied = live_aliases(alternate_source.as_ref(), &alternate_index, kind)?;
        if expected.is_empty() || supplied.is_empty() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!("Required sound family {} is empty", kind.kind),
            ));
        }
        for alias in expected.keys() {
            let range = supplied.get(alias).ok_or_else(|| {
                io::Error::new(
                    io::ErrorKind::InvalidData,
                    format!(
                        "The alternate source is missing required sound family {} alias {alias}",
                        kind.kind
                    ),
                )
            })?;
            let bytes = alternate_source.read_range(
                lycoris_core::DiskIndex(kind.disk),
                range.start,
                range.end - range.start,
            )?;
            validate_spoken_container(&bytes, kind.kind, *alias)?;
        }
        match kind.kind {
            3 => coverage.dialogue_aliases = expected.len(),
            0 | 4 => coverage.battle_voice_aliases += expected.len(),
            1 | 2 => coverage.file_sound_aliases += expected.len(),
            _ => {}
        }
    }
    validate_event_vocals(
        active_source.as_ref(),
        &active_index,
        alternate_source.as_ref(),
        &alternate_index,
        &mut coverage,
    )?;
    // The ending movies' SAC bodies are entirely authored BGM. The other admitted
    // movie soundtracks match across releases. The exclusive USA title
    // montage's unmapped foreground is handled by a declared request policy,
    // never by presenting its original soundtrack as Japanese speech.
    coverage.movie_policy = PrimaryMoviePolicy::for_languages(active_language, language);
    let validated = ValidatedAudioSource {
        path: std::fs::canonicalize(alternate)?,
        build: alternate_identity.build,
        language,
        coverage,
    };
    active_source.validate_revision(&revision.0)?;
    alternate_source.validate_revision(&revision.1)?;
    if cache.len() >= 8 {
        cache.clear();
    }
    cache.insert(revision, validated.clone());
    Ok(validated)
}

fn validate_spoken_container(bytes: &[u8], kind: u32, alias: u32) -> io::Result<()> {
    let checked = || -> io::Result<()> {
        let container = Seqw::parse(bytes)?;
        let end = container.sections().wave_adpcm.end;
        let mut playable = false;
        for instrument in container.instruments() {
            for zone in container.zones(instrument.index)? {
                let bounded = zone
                    .sample_offset
                    .and_then(|offset| offset.checked_add(16))
                    .is_some_and(|block_end| block_end <= end);
                if !bounded {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidData,
                        "vocal sample pointer does not contain one bounded ADPCM block",
                    ));
                }
                playable = true;
            }
        }
        if !playable {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "vocal container has no playable sample zone",
            ));
        }
        Ok(())
    };
    checked().map_err(|error| {
        io::Error::new(
            io::ErrorKind::InvalidData,
            format!("Sound family {kind} alias {alias} is invalid: {error}"),
        )
    })
}

fn validate_event_vocals(
    active: &dyn AssetSource,
    active_index: &SoundIndex,
    alternate: &dyn AssetSource,
    alternate_index: &SoundIndex,
    coverage: &mut AudioLanguageCoverage,
) -> io::Result<()> {
    let kind = SOUND_KINDS
        .iter()
        .find(|kind| kind.kind == 5)
        .ok_or_else(|| io::Error::other("Native event sound family is missing"))?;
    let expected = live_aliases(active, active_index, kind)?;
    let supplied = live_aliases(alternate, alternate_index, kind)?;
    for alias in EVENT_VOCAL_BANKS {
        let range = expected.get(&alias).ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::InvalidData,
                format!("Active event vocal bank{alias} is missing"),
            )
        })?;
        let active_bytes = active.read_range(
            lycoris_core::DiskIndex(kind.disk),
            range.start,
            range.end - range.start,
        )?;
        let active_bank = Seqw::parse(&active_bytes)?;
        let required: Vec<_> = active_bank
            .instruments()
            .iter()
            .filter(|instrument| EVENT_VOCAL_PROGRAMS.contains(&instrument.program))
            .collect();
        if required.is_empty() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!("Active event bank{alias} has no required vocal programs"),
            ));
        }
        let range = supplied.get(&alias).ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::InvalidData,
                format!("The alternate source is missing required event vocal bank{alias}"),
            )
        })?;
        let bytes = alternate.read_range(
            lycoris_core::DiskIndex(kind.disk),
            range.start,
            range.end - range.start,
        )?;
        let container = Seqw::parse(&bytes)?;
        for required in &required {
            let program = container.program(required.program).ok_or_else(|| {
                io::Error::new(
                    io::ErrorKind::InvalidData,
                    format!(
                        "Alternate event bank{alias} lacks required vocal program{}",
                        required.program
                    ),
                )
            })?;
            let zones = container.zones(program.index)?;
            if zones.is_empty()
                || zones.iter().any(|zone| zone.sample_offset.is_none())
                || container.body(program.index)?.len() < 16
            {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    format!(
                        "Alternate event bank{alias} program{} has no bounded playable vocal body",
                        required.program
                    ),
                ));
            }
        }
        coverage.event_vocal_banks += 1;
        coverage.event_vocal_programs += required.len();
    }
    Ok(())
}

fn live_aliases(
    source: &dyn AssetSource,
    index: &SoundIndex,
    kind: &lycoris_formats::seqw::SoundKind,
) -> io::Result<BTreeMap<u32, std::ops::Range<u64>>> {
    let table = index.table(kind)?;
    let bytes = source.size(table.disk())?;
    let mut result = BTreeMap::new();
    for slot in 0..table.len() {
        let Some(range) = table.span(slot, bytes)? else {
            continue;
        };
        if range.is_empty() {
            continue;
        }
        if range.end - range.start > BANK_LIMIT {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "A required sound container exceeds the validation limit",
            ));
        }
        result.entry(table.alias(slot)?).or_insert(range);
    }
    Ok(result)
}

pub fn resolve_primary_source(
    active: &Path,
    settings: &crate::config::AudioSettings,
) -> io::Result<ResolvedAudioLanguage> {
    let active_language = identify_language(active)?;
    let configured = settings.primary_language.unwrap_or(active_language);
    let plan = voice_plan(settings, active_language);
    let mut result = ResolvedAudioLanguage {
        active: active_language,
        configured,
        effective: active_language,
        primary_voice_source: None,
        plan: Default::default(),
        movie_policy: PrimaryMoviePolicy::ActiveSource,
        alternate: None,
        status: format!("{} audio from the active game", active_language.label()),
    };
    let Some(path) = settings.alternate_voice_source.as_deref() else {
        if settings.voice_mix != VoiceMix::Whole {
            result.status = format!(
                "{} needs both languages; {} remains effective. Locate the other-language game.",
                settings.voice_mix.label(),
                active_language.label()
            );
        } else if configured != active_language {
            result.status = format!(
                "{} is configured but its source is unavailable; {} remains effective. Locate the other-language game.",
                configured.label(),
                active_language.label()
            );
        }
        return Ok(result);
    };
    match validate_alternate_source(active, path) {
        Ok(source) => {
            if settings.voice_mix != VoiceMix::Whole {
                if !source.coverage.complete() {
                    result.status = format!(
                        "{} is configured; {} remains effective: {}",
                        settings.voice_mix.label(),
                        active_language.label(),
                        source.coverage.unresolved.join("; ")
                    );
                } else if plan.any_other() {
                    // Movies keep the loaded game's own soundtrack.
                    result.primary_voice_source = Some(source.path.clone());
                    result.plan = plan;
                    result.status = format!(
                        "{} voices: each speaker in their own language.",
                        settings.voice_mix.label()
                    );
                } else {
                    result.status = format!(
                        "{} voices: every speaker is {}.",
                        settings.voice_mix.label(),
                        active_language.label()
                    );
                }
            } else if configured != active_language {
                if source.coverage.complete() {
                    result.effective = source.language;
                    result.primary_voice_source = Some(source.path.clone());
                    result.movie_policy = source.coverage.movie_policy;
                    result.status = format!(
                        "{} primary audio; {}. Source routing applies at the next playback session",
                        source.language.label(),
                        result.movie_policy.status()
                    );
                } else {
                    result.status = format!(
                        "{} is configured; {} remains effective: {}",
                        configured.label(),
                        active_language.label(),
                        source.coverage.unresolved.join("; ")
                    );
                }
            } else if !source.coverage.complete() {
                result.status = format!(
                    "{} source validated; alternate routing unavailable: {}",
                    source.language.label(),
                    source.coverage.unresolved.join("; ")
                );
            }
            result.alternate = Some(source);
        }
        Err(error) => {
            result.status = format!(
                "The configured alternate source cannot be used: {error}. {} remains effective; locate the source again.",
                active_language.label()
            )
        }
    }
    Ok(result)
}

impl AudioLanguage {
    pub fn parse(value: &str) -> Option<Self> {
        match value.trim().to_ascii_lowercase().as_str() {
            "english" | "en" => Some(Self::English),
            "japanese" | "ja" => Some(Self::Japanese),
            _ => None,
        }
    }

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::English => "english",
            Self::Japanese => "japanese",
        }
    }

    pub const fn setting(self) -> &'static str {
        self.as_str()
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::English => "English",
            Self::Japanese => "Japanese",
        }
    }

    pub const fn from_build(build: GameBuild) -> Option<Self> {
        match build {
            GameBuild::Usa => Some(Self::English),
            GameBuild::Japan => Some(Self::Japanese),
            GameBuild::Debug | GameBuild::Unknown => None,
        }
    }
}

#[cfg(test)]
#[path = "../tests/unit/audio_language/tests.rs"]
mod tests;
