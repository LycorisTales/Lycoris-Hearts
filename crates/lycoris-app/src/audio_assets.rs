use lycoris_audio::{
    bank::SeBank,
    bgm_schedule::music_disk_index,
    playback_service::{AssetDelivery, AssetDemand, AssetEvent, AssetKey, BankSource},
    sac_playback::PreparedSac,
    voice_schedule::VOICE_KIND,
};
use lycoris_core::DiskIndex;
use lycoris_formats::{
    seqw::{KEEP_SE_DISK, MapSlot, SOUND_KINDS, SoundIndex, map_bank},
    source::{AssetSource, DEFAULT_READ_LIMIT, open_source},
};
use lycoris_session_assets::voice_source::SecondaryVoiceSource;
use std::{
    collections::HashSet,
    io,
    path::PathBuf,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
        mpsc::{self, RecvTimeoutError, Sender},
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

pub const EVENT_SE_KIND: u32 = 5;
/// Bytes one SE bank or voice container may reach.
pub const BANK_LIMIT: u64 = 64 * 1024 * 1024;
/// Bytes one BGM stream may reach.
pub const BGM_LIMIT: u64 = 128 * 1024 * 1024;
/// Bytes the sound index may reach.
pub const SOUND_INDEX_LIMIT: u64 = 8 * 1024 * 1024;
/// How long the loader waits on an empty demand queue before it re-reads the
/// cancel flag. It bounds how long [`AssetLoader::finish`] can block.
const LOADER_POLL: Duration = Duration::from_millis(25);

/// One voiced page, as the **session** held it.
///
/// `playback-session.md` §14: the hold ends when the body's own length has
/// played, `EventAssets::voice_length` converted to Runs at 60 per second. The
/// service plays the same body; `VoiceComparison` is where the two meet. The
/// figure now comes from the live publication that asked for the voice rather
/// than from a replay of it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct VoiceRequestFact {
    pub tick: u64,
    pub alias: u32,
    /// `AudioState::voice.ticks` at the Run that started it. Zero when the
    /// provider could not answer.
    pub hold_ticks: u64,
}

/// What residency this run actually asked for, and when.
///
/// The name is the report's: `metrics.rs` prints these fields under `assets`.
/// What changed is where they come from — a throwaway session that replayed
/// the whole tick range before the run, or the run itself. `ticks` is
/// therefore **0** now, and `seconds` is the wall clock the loader thread spent
/// reading, off the startup path entirely.
#[derive(Clone, Debug, Default)]
pub struct ProbeOutcome {
    pub ticks: u64,
    pub seconds: f64,
    pub publications: u64,
    pub requests: u64,
    pub bank_aliases: Vec<u32>,
    pub voice_aliases: Vec<u32>,
    /// Kind-3 aliases the dual-language mode's second source was asked for.
    pub voice_aliases_secondary: Vec<u32>,
    pub music: Vec<u32>,
    pub voices: Vec<VoiceRequestFact>,
    pub notes: Vec<String>,
    /// Always false on the lazy path: nothing is bounded by a tick count any
    /// more, so nothing can be truncated by one.
    pub truncated: bool,
}

/// What the loader read, and what it could not.
#[derive(Clone, Debug, Default)]
pub struct AssetFacts {
    pub banks_loaded: usize,
    pub voices_loaded: usize,
    pub voice_bytes: u64,
    /// Second-lane voice containers read from the dual-language mode's other
    /// release. Zero — and the mode off — for every ordinary run.
    pub voices_secondary_loaded: usize,
    pub voice_secondary_bytes: u64,
    pub music_prepared: usize,
    pub music_refused: usize,
    pub notes: Vec<String>,
}

/// The loader's own report, readable while it is still working.
#[derive(Clone, Debug, Default)]
pub struct LoaderReport {
    pub outcome: ProbeOutcome,
    pub facts: AssetFacts,
}

fn push_unique(list: &mut Vec<u32>, value: u32) {
    if !list.contains(&value) {
        list.push(value);
    }
}

/// Validate locally extracted SAC reference files in Pass1, IDCT, Pass3 order.
#[allow(dead_code)]
pub fn read_sac_tables(paths: &[PathBuf; 3]) -> io::Result<lycoris_formats::sac::decoder::Tables> {
    lycoris_audio::sac_tables::read_files(paths)
}

/// Prefer verified local table files, otherwise load from the user's game source.
/// Preparation is cached and shared with movie audio; callbacks never do I/O.
pub fn resolve_sac_tables(
    setting: Option<&[PathBuf; 3]>,
    game: Option<&std::path::Path>,
) -> io::Result<lycoris_audio::sac_tables::Resolved> {
    lycoris_audio::sac_tables::resolve(setting, game)
}

fn read_sound_entry(
    source: &dyn AssetSource,
    index: &SoundIndex,
    kind: u32,
    alias: u32,
) -> io::Result<Option<Vec<u8>>> {
    let Some(entry) = SOUND_KINDS.iter().find(|entry| entry.kind == kind) else {
        return Ok(None);
    };
    let table = index.table(entry)?;
    let Ok(slot) = table.slot_of(alias) else {
        return Ok(None);
    };
    let disk_bytes = source.size(table.disk())?;
    let Some(range) = table.span(slot, disk_bytes)? else {
        return Ok(None);
    };
    let length = range.end - range.start;
    if length == 0 || length > BANK_LIMIT {
        return Ok(None);
    }
    Ok(Some(source.read_range(
        table.disk(),
        range.start,
        length,
    )?))
}

fn prepare_music(
    source: &dyn AssetSource,
    music: u32,
    tables: &Arc<lycoris_formats::sac::decoder::Tables>,
) -> io::Result<Option<PreparedSac>> {
    let Some(disk) = music_disk_index(music) else {
        return Ok(None);
    };
    let index = DiskIndex(disk);
    let size = source.size(index)?;
    if size == 0 || size > BGM_LIMIT {
        return Ok(None);
    }
    let bytes = source.read_range(index, 0, size)?;
    Ok(Some(PreparedSac::new(
        Arc::from(bytes),
        Arc::clone(tables),
    )?))
}

/// The loader thread and the handle that stops it.
pub struct AssetLoader {
    demand: Sender<AssetDemand>,
    report: Arc<Mutex<LoaderReport>>,
    cancel: Arc<AtomicBool>,
    handle: Option<JoinHandle<()>>,
}

impl AssetLoader {
    /// Start the loader. It opens its own source and reads the sound index on
    /// its own thread, so **nothing here is on the startup path**.
    /// The dual-language recording mode's **second** voice source is the only
    /// optional argument; pass `None` for the single-lane loader every
    /// ordinary run uses.
    ///
    /// The second source is opened on the loader's own thread for the same
    /// reason the first is — `Box<dyn AssetSource>` is not `Send` — and is
    /// read for kind-3 dialogue voices only. Nothing else on either lane comes
    /// from it: BGM and SE stay with `game_path`.
    pub fn spawn_with_second_voice_source(
        game_path: PathBuf,
        tables: Option<[PathBuf; 3]>,
        voice_source_2: Option<PathBuf>,
        delivery: AssetDelivery,
    ) -> io::Result<Self> {
        Self::spawn_with_voice_sources(game_path, tables, None, voice_source_2, delivery)
    }

    /// Primary language and explicit recording source have separate routing.
    /// Only speech follows primary; music and ordinary effects stay active.
    pub fn spawn_with_voice_sources(
        game_path: PathBuf,
        tables: Option<[PathBuf; 3]>,
        primary_voice_source: Option<PathBuf>,
        voice_source_2: Option<PathBuf>,
        delivery: AssetDelivery,
    ) -> io::Result<Self> {
        let (demand, demands) = mpsc::channel::<AssetDemand>();
        let report = Arc::new(Mutex::new(LoaderReport::default()));
        let cancel = Arc::new(AtomicBool::new(false));
        let thread_report = Arc::clone(&report);
        let thread_cancel = Arc::clone(&cancel);
        let handle = thread::Builder::new()
            .name("lycoris-audio-assets".to_owned())
            .spawn(move || {
                run_loader(
                    &game_path,
                    tables.as_ref(),
                    primary_voice_source.as_deref(),
                    voice_source_2.as_deref(),
                    &delivery,
                    &demands,
                    &thread_cancel,
                    &thread_report,
                );
            })?;
        Ok(Self {
            demand,
            report,
            cancel,
            handle: Some(handle),
        })
    }

    /// The sending half the publication adapter declares into.
    #[must_use]
    pub fn demand_sender(&self) -> Sender<AssetDemand> {
        self.demand.clone()
    }

    /// What the loader has done so far. Safe to read at any time.
    #[must_use]
    pub fn report(&self) -> LoaderReport {
        self.report
            .lock()
            .map(|report| report.clone())
            .unwrap_or_default()
    }

    /// Stop the loader and take its final report.
    pub fn finish(&mut self) -> LoaderReport {
        self.cancel.store(true, Ordering::Release);
        let failed = match self.handle.take() {
            Some(handle) => handle.join().is_err(),
            None => false,
        };
        let mut report = self.report();
        if failed {
            report
                .facts
                .notes
                .push("the audio asset loader thread failed".to_owned());
        }
        report
    }
}

impl Drop for AssetLoader {
    fn drop(&mut self) {
        let _ = self.finish();
    }
}

/// Update the shared report under its lock, and never panic if it is poisoned.
fn amend(report: &Mutex<LoaderReport>, edit: impl FnOnce(&mut LoaderReport)) {
    if let Ok(mut held) = report.lock() {
        edit(&mut held);
    }
}

#[allow(clippy::too_many_arguments)]
fn run_loader(
    game_path: &std::path::Path,
    table_paths: Option<&[PathBuf; 3]>,
    primary_voice_source: Option<&std::path::Path>,
    voice_source_2: Option<&std::path::Path>,
    delivery: &AssetDelivery,
    demands: &mpsc::Receiver<AssetDemand>,
    cancel: &AtomicBool,
    report: &Mutex<LoaderReport>,
) {
    let source = match open_source(game_path, DEFAULT_READ_LIMIT) {
        Ok(source) => Some(source),
        Err(error) => {
            amend(report, |held| {
                held.facts.notes.push(format!(
                    "the audio asset loader could not open the source: {error}; nothing can be \
                     prepared"
                ));
            });
            None
        }
    };
    let index = match source.as_ref() {
        Some(source) => match SoundIndex::load(source.as_ref(), SOUND_INDEX_LIMIT) {
            Ok(index) => Some(index),
            Err(error) => {
                amend(report, |held| {
                    held.facts
                        .notes
                        .push(format!("the sound index could not be read: {error}"));
                });
                None
            }
        },
        None => None,
    };
    let primary = primary_voice_source.and_then(|path| match open_source(path, DEFAULT_READ_LIMIT) {
        Ok(source) => Some(source),
        Err(error) => {
            amend(report, |held| held.facts.notes.push(format!(
                "the selected primary speech source {} could not open: {error}; primary speech is unavailable, with no per-cue language fallback", path.display()
            )));
            None
        }
    });
    let primary_index =
        primary
            .as_deref()
            .and_then(|source| match SoundIndex::load(source, SOUND_INDEX_LIMIT) {
                Ok(index) => Some(index),
                Err(error) => {
                    amend(report, |held| {
                        held.facts
                            .notes
                            .push(format!("the primary speech index could not load: {error}"))
                    });
                    None
                }
            });
    let tables = match resolve_sac_tables(table_paths, Some(game_path)) {
        Ok(resolved) => {
            let notes = resolved.notes;
            amend(report, |held| held.facts.notes.extend(notes));
            Some(resolved.tables)
        }
        Err(error) => {
            amend(report, |held| {
                held.facts
                    .notes
                    .push(format!("the SAC reference tables did not load: {error}"));
            });
            None
        }
    };
    // The dual-language recording mode's second voice source, opened here for
    // the same reason the first source is: it is not `Send`.
    let mut secondary = match voice_source_2 {
        Some(path) => match SecondaryVoiceSource::open(path) {
            Ok(source) => {
                let describe = source.describe();
                amend(report, |held| held.facts.notes.push(describe));
                Some(source)
            }
            Err(error) => {
                amend(report, |held| {
                    held.facts.notes.push(format!(
                        "the second voice source {} could not be opened: {error}; lane 2 stays                          silent",
                        path.display()
                    ));
                });
                None
            }
        },
        None => None,
    };
    let mut done: HashSet<(AssetKey, u32)> = HashSet::new();
    loop {
        let demand = match demands.recv_timeout(LOADER_POLL) {
            Ok(demand) => demand,
            Err(RecvTimeoutError::Timeout) => {
                if cancel.load(Ordering::Acquire) {
                    return;
                }
                continue;
            }
            Err(RecvTimeoutError::Disconnected) => return,
        };
        // Every demand is recorded, including a repeat: a page spoken twice is
        // two voiced pages in the report even though it is one read.
        record_demand(report, &demand);
        if !demand.fresh || (demand.bank.is_none() && !done.insert((demand.key, demand.alias))) {
            continue;
        }
        // A fresh voice demand is answered on both lanes: the same alias, the
        // other release's container. A miss is a line voiced in one language
        // only, and is named rather than dropped.
        if let (AssetKey::Voice(alias), Some(second)) = (demand.key, secondary.as_mut()) {
            let event = match second.take_container(alias) {
                Ok(Some(container)) => Some(AssetEvent::VoiceSecondary { alias, container }),
                Ok(None) => Some(AssetEvent::Unavailable {
                    key: AssetKey::VoiceSecondary(alias),
                    reason: "the second voice source does not carry this alias; lane 2 stays                              silent for this page"
                        .to_owned(),
                }),
                Err(error) => Some(AssetEvent::Unavailable {
                    key: AssetKey::VoiceSecondary(alias),
                    reason: format!("the second voice source could not be read: {error}"),
                }),
            };
            if let Some(event) = event {
                if let AssetEvent::VoiceSecondary { container, .. } = &event {
                    let bytes = container.len() as u64;
                    amend(report, |held| {
                        held.facts.voices_secondary_loaded += 1;
                        held.facts.voice_secondary_bytes =
                            held.facts.voice_secondary_bytes.saturating_add(bytes);
                    });
                }
                if delivery.send(event).is_err() {
                    return;
                }
            }
        }
        let started = Instant::now();
        let outcome = load_one_with_primary(
            source.as_deref(),
            index.as_ref(),
            tables.as_ref(),
            &demand,
            primary_voice_source.map(|_| (primary.as_deref(), primary_index.as_ref())),
        );
        let seconds = started.elapsed().as_secs_f64();
        match outcome {
            Ok(event) => {
                record_loaded(report, &event, seconds);
                if delivery.send(event).is_err() {
                    return;
                }
            }
            Err(reason) => {
                amend(report, |held| {
                    held.outcome.seconds += seconds;
                    held.facts
                        .notes
                        .push(format!("{} was not prepared: {reason}", demand.key.label()));
                    if matches!(demand.key, AssetKey::Bgm(_)) {
                        held.facts.music_refused += 1;
                    }
                });
                let refusal = match demand.bank {
                    Some(bank) => AssetEvent::BankReady {
                        stamp: bank.stamp,
                        bank: None,
                        reason: Some(reason),
                    },
                    None => AssetEvent::Unavailable {
                        key: demand.key,
                        reason,
                    },
                };
                if delivery.send(refusal).is_err() {
                    return;
                }
            }
        }
        if cancel.load(Ordering::Acquire) {
            return;
        }
    }
}

fn record_demand(report: &Mutex<LoaderReport>, demand: &AssetDemand) {
    amend(report, |held| {
        held.outcome.requests += 1;
        match demand.key {
            AssetKey::Bank(_) => {
                if demand
                    .bank
                    .is_none_or(|bank| matches!(bank.source, BankSource::Event(_)))
                {
                    push_unique(&mut held.outcome.bank_aliases, demand.alias);
                }
                if let Some(bank) = demand.bank {
                    held.facts.notes.push(format!(
                        "SE bank {} residency {:?} declared at tick {} generation {}",
                        bank.stamp.slot, bank.source, bank.stamp.tick, bank.stamp.generation
                    ));
                }
            }
            AssetKey::FileSe { bank, alias } => {
                held.facts.notes.push(format!(
                    "file SE {bank}/{alias} requested at tick {}",
                    demand.tick
                ));
            }
            AssetKey::Voice(alias) => {
                push_unique(&mut held.outcome.voice_aliases, alias);
                held.outcome.voices.push(VoiceRequestFact {
                    tick: demand.tick,
                    alias,
                    hold_ticks: demand.hold_ticks,
                });
            }
            // The second lane is answered from the same `Voice` demand — the
            // page asks once and both lanes read the same alias — so this key
            // never arrives as a demand of its own. It exists so a delivery
            // and a refusal can name the lane they belong to.
            AssetKey::VoiceSecondary(alias) => {
                push_unique(&mut held.outcome.voice_aliases_secondary, alias);
            }
            AssetKey::Bgm(music) => push_unique(&mut held.outcome.music, music),
        }
    });
}

fn record_loaded(report: &Mutex<LoaderReport>, event: &AssetEvent, seconds: f64) {
    amend(report, |held| {
        held.outcome.seconds += seconds;
        match event {
            AssetEvent::Bank(_) | AssetEvent::FileSe { .. } => held.facts.banks_loaded += 1,
            AssetEvent::BankReady { bank: Some(_), .. } => held.facts.banks_loaded += 1,
            AssetEvent::Voice { container, .. } => {
                held.facts.voices_loaded += 1;
                held.facts.voice_bytes = held
                    .facts
                    .voice_bytes
                    .saturating_add(container.len() as u64);
            }
            AssetEvent::Bgm { .. } => held.facts.music_prepared += 1,
            _ => {}
        }
    });
}

/// Read and prepare one asset, or say in one sentence why it will never exist.
fn load_one(
    source: Option<&dyn AssetSource>,
    index: Option<&SoundIndex>,
    tables: Option<&Arc<lycoris_formats::sac::decoder::Tables>>,
    demand: &AssetDemand,
) -> Result<AssetEvent, String> {
    load_one_with_primary(source, index, tables, demand, None)
}

fn load_one_with_primary(
    source: Option<&dyn AssetSource>,
    index: Option<&SoundIndex>,
    tables: Option<&Arc<lycoris_formats::sac::decoder::Tables>>,
    demand: &AssetDemand,
    primary: Option<(Option<&dyn AssetSource>, Option<&SoundIndex>)>,
) -> Result<AssetEvent, String> {
    // Native LIP/VSC census confirms every kind1/2 entry is a character
    // vocal clip (one live sample/one-note sequence), not an ordinary SE bank.
    let spoken = matches!(
        demand.key,
        AssetKey::Voice(_) | AssetKey::FileSe { bank: -2 | -3, .. }
    ) || demand
        .bank
        .is_some_and(|bank| matches!(bank.source, BankSource::Battle { .. }));
    let (source, index) = if spoken {
        primary.unwrap_or((source, index))
    } else {
        (source, index)
    };
    let Some(source) = source else {
        return Err("the loader has no source".to_owned());
    };
    match demand.key {
        AssetKey::Bank(slot) => {
            let origin = demand
                .bank
                .map_or(BankSource::Event(demand.alias), |bank| bank.source);
            let (label, bytes) = match origin {
                BankSource::Keep => {
                    let disk = DiskIndex(KEEP_SE_DISK);
                    let size = source.size(disk).map_err(|error| error.to_string())?;
                    if size > BANK_LIMIT {
                        return Err("KEEPSE exceeds the bank byte budget".to_owned());
                    }
                    (
                        "keep".to_owned(),
                        Some(
                            source
                                .read_range(disk, 0, size)
                                .map_err(|error| error.to_string())?,
                        ),
                    )
                }
                BankSource::Map(map) => {
                    let bytes = match map_bank(source, map, BANK_LIMIT as usize)
                        .map_err(|error| error.to_string())?
                    {
                        MapSlot::Bank(bytes) => Some(bytes),
                        MapSlot::Absent => None,
                        MapSlot::NotABank => {
                            return Err(format!("map {map} slot 9 is not a SEQW bank"));
                        }
                    };
                    (format!("map:{map}"), bytes)
                }
                BankSource::Event(alias) => {
                    let index = index.ok_or_else(|| "the sound index was not read".to_owned())?;
                    let bytes = read_sound_entry(source, index, EVENT_SE_KIND, alias)
                        .map_err(|error| error.to_string())?
                        .ok_or_else(|| format!("alias {alias} is an empty sound slot"))?;
                    (format!("kind:5/{alias}"), Some(bytes))
                }
                BankSource::Battle { kind, alias } => {
                    if !matches!(kind, 0 | 4) {
                        return Err(format!("invalid battle voice kind {kind}"));
                    }
                    let index = index.ok_or_else(|| "the sound index was not read".to_owned())?;
                    let bytes = read_sound_entry(source, index, kind, alias)
                        .map_err(|error| error.to_string())?
                        .ok_or_else(|| {
                            format!("battle voice kind{kind}/{alias} is an empty sound slot")
                        })?;
                    (format!("battle:{kind}/{alias}"), Some(bytes))
                }
            };
            let mut bank = bytes
                .map(|bytes| SeBank::load(slot, label, bytes))
                .transpose()
                .map_err(|error| error.to_string())?;
            if let BankSource::Event(alias) = origin
                && crate::audio_language::EVENT_VOCAL_BANKS.contains(&alias)
                && let Some((primary_source, primary_index)) = primary
                && let Some(bank) = bank.as_mut()
            {
                let primary_source = primary_source
                    .ok_or_else(|| "selected primary vocal source is unavailable".to_owned())?;
                let primary_index = primary_index
                    .ok_or_else(|| "selected primary vocal index is unavailable".to_owned())?;
                let other = read_sound_entry(primary_source, primary_index, EVENT_SE_KIND, alias)
                    .map_err(|error| error.to_string())?
                    .ok_or_else(|| format!("required alternate vocal bank{alias} is missing"))?;
                let other = SeBank::load(slot, format!("primary vocal:{alias}"), other)
                    .map_err(|error| error.to_string())?;
                bank.replace_voice_programs(&other, &crate::audio_language::EVENT_VOCAL_PROGRAMS)
                    .map_err(|error| error.to_string())?;
            }
            match demand.bank {
                Some(load) => Ok(AssetEvent::BankReady {
                    stamp: load.stamp,
                    bank,
                    reason: None,
                }),
                None => bank
                    .map(AssetEvent::Bank)
                    .ok_or_else(|| "the bank is absent".to_owned()),
            }
        }
        AssetKey::FileSe { bank, alias } => {
            // PlaySe2FE578..2FE5CC: -2 -> kind1, -3 -> kind2; no voice base.
            let kind = match bank {
                -2 => 1,
                -3 => 2,
                _ => return Err(format!("invalid file-SE bank {bank}")),
            };
            let index = index.ok_or_else(|| "the sound index was not read".to_owned())?;
            let container = read_sound_entry(source, index, kind, alias)
                .map_err(|e| e.to_string())?
                .ok_or_else(|| format!("kind{kind} alias{alias} is an empty sound slot"))?;
            Ok(AssetEvent::FileSe {
                bank,
                alias,
                container,
            })
        }
        AssetKey::VoiceSecondary(alias) => Err(format!(
            "second-lane voice alias {alias} is read beside its first-lane demand, never as a              demand of its own"
        )),
        AssetKey::Voice(alias) => {
            let index = index.ok_or_else(|| "the sound index was not read".to_owned())?;
            let container = read_sound_entry(source, index, VOICE_KIND, alias)
                .map_err(|error| error.to_string())?
                .ok_or_else(|| format!("alias {alias} is an empty sound slot"))?;
            Ok(AssetEvent::Voice { alias, container })
        }
        AssetKey::Bgm(music) => {
            // Missing or unsupported source tables are reported during preparation.
            let tables = tables.ok_or_else(|| {
                "no SAC reference tables were resolved, so a SAC stream cannot be decoded"
                    .to_owned()
            })?;
            let prepared = prepare_music(source, music, tables)
                .map_err(|error| error.to_string())?
                .ok_or_else(|| format!("music {music} is outside InitMusicList's 134 rows"))?;
            Ok(AssetEvent::Bgm { music, prepared })
        }
    }
}

#[cfg(test)]
#[path = "../tests/unit/audio_assets/tests.rs"]
mod tests;

#[cfg(test)]
#[path = "../tests/unit/audio_assets/file_se_tests.rs"]
mod file_se_tests;
