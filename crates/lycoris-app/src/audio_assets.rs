use lycoris_audio::timeline::RECORDING_LANES;
use lycoris_audio::{
    bank::SeBank,
    bgm_schedule::music_disk_index,
    playback_service::{AssetDelivery, AssetDemand, AssetEvent, AssetKey, BankSource},
    sac_playback::PreparedSac,
    voice_schedule::VOICE_KIND,
};
use lycoris_core::DiskIndex;
use lycoris_formats::voice_cast::VoicePlan;
use lycoris_formats::{
    seqw::{KEEP_SE_DISK, MapSlot, SOUND_KINDS, SoundIndex, map_bank},
    source::{AssetSource, DEFAULT_READ_LIMIT, open_source},
};
use lycoris_session_assets::voice_source::SecondaryVoiceSource;
use std::{
    collections::HashSet,
    io,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex, MutexGuard,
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
/// The hold ends when the body's own length has played,
/// `EventAssets::voice_length` converted to Runs at 60 per second. The
/// service plays the same body; `VoiceComparison` is where the two meet. The
/// figure comes from the live publication that asked for the voice.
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

/// A primary speech source the loader has been asked to read from instead,
/// waiting for the loader thread to take it. `Some(None)` is a switch back to
/// the game's own source.
type PrimarySwitch = Mutex<Option<(Option<PathBuf>, VoicePlan)>>;

fn lock_switch(switch: &PrimarySwitch) -> MutexGuard<'_, Option<(Option<PathBuf>, VoicePlan)>> {
    switch.lock().unwrap_or_else(|error| error.into_inner())
}

/// The selected primary speech source as the loader thread holds it. It is not
/// `Send`, so it is opened there, at start and again on every live switch.
struct PrimarySpeech {
    /// `None` leaves speech on the game's own source.
    selected: Option<PathBuf>,
    /// Which speakers' sounds come from `selected`; the rest stay with the
    /// game's own source.
    plan: VoicePlan,
    source: Option<Box<dyn AssetSource>>,
    index: Option<SoundIndex>,
}

impl PrimarySpeech {
    fn open(selected: Option<PathBuf>, plan: VoicePlan, report: &Mutex<LoaderReport>) -> Self {
        let source =
            selected
                .as_deref()
                .and_then(|path| match open_source(path, DEFAULT_READ_LIMIT) {
                    Ok(source) => Some(source),
                    Err(error) => {
                        amend(report, |held| {
                            held.facts.notes.push(format!(
                                "the selected primary speech source {} could not open: {error}; \
                                 primary speech is unavailable, with no per-cue language fallback",
                                path.display()
                            ))
                        });
                        None
                    }
                });
        let index = source.as_deref().and_then(|source| {
            match SoundIndex::load(source, SOUND_INDEX_LIMIT) {
                Ok(index) => Some(index),
                Err(error) => {
                    amend(report, |held| {
                        held.facts
                            .notes
                            .push(format!("the primary speech index could not load: {error}"))
                    });
                    None
                }
            }
        });
        Self {
            selected,
            plan,
            source,
            index,
        }
    }

    /// Take a live switch: open the new source and forget every dialogue
    /// voice read so far, so a page the producer declares fresh again is read
    /// from it instead of being skipped as done.
    fn switch(
        &mut self,
        selected: Option<PathBuf>,
        plan: VoicePlan,
        done: &mut HashSet<(AssetKey, u32)>,
        report: &Mutex<LoaderReport>,
    ) {
        let note = match selected.as_deref() {
            Some(path) => format!(
                "primary speech switched to {}; voices declared from now on are read from it",
                path.display()
            ),
            None => "primary speech switched to the game's own source; voices declared from now \
                     on are read from it"
                .to_owned(),
        };
        amend(report, |held| held.facts.notes.push(note));
        *self = Self::open(selected, plan, report);
        done.retain(|(key, _)| !matches!(key, AssetKey::Voice(_)));
    }

    /// What [`load_one_with_primary`] routes speech through. A selected source
    /// that did not open is unavailable speech, never the game's own.
    fn routing(&self) -> Option<(Option<&dyn AssetSource>, Option<&SoundIndex>)> {
        self.selected
            .as_ref()
            .map(|_| (self.source.as_deref(), self.index.as_ref()))
    }

    /// [`Self::routing`] for one demand: the selected source when the plan
    /// gives this sound's speaker to it, else the game's own (`None`). An
    /// event vocal bank's crowd voices have no speaker and go with the rest.
    fn routing_for(
        &self,
        demand: &AssetDemand,
    ) -> Option<(Option<&dyn AssetSource>, Option<&SoundIndex>)> {
        let other = match spoken_sound(demand) {
            Some((kind, alias)) => self.plan.uses_other(kind, alias),
            None => self.plan.rest_uses_other(),
        };
        if other { self.routing() } else { None }
    }
}

/// The loader thread and the handle that stops it.
pub struct AssetLoader {
    demand: Sender<AssetDemand>,
    report: Arc<Mutex<LoaderReport>>,
    cancel: Arc<AtomicBool>,
    switch: Arc<PrimarySwitch>,
    handle: Option<JoinHandle<()>>,
}

impl AssetLoader {
    /// Start the loader. It opens its own source and reads the sound index on
    /// its own thread, so **nothing here is on the startup path**.
    ///
    /// The primary language and the recording tracks route separately. Only
    /// speech follows either; music and ordinary effects stay with
    /// `game_path`. The recording tracks' other-language source is opened on
    /// the loader's own thread for the same reason the first is —
    /// `Box<dyn AssetSource>` is not `Send` — and is read for kind-3
    /// dialogue voices only.
    pub fn spawn_with_voice_sources(
        game_path: PathBuf,
        primary_voice_source: Option<PathBuf>,
        primary_voice_plan: VoicePlan,
        recording: Option<crate::audio_language::RecordingVoices>,
        delivery: AssetDelivery,
    ) -> io::Result<Self> {
        let (demand, demands) = mpsc::channel::<AssetDemand>();
        let report = Arc::new(Mutex::new(LoaderReport::default()));
        let cancel = Arc::new(AtomicBool::new(false));
        let switch = Arc::new(PrimarySwitch::new(None));
        let thread_report = Arc::clone(&report);
        let thread_cancel = Arc::clone(&cancel);
        let thread_switch = Arc::clone(&switch);
        let handle = thread::Builder::new()
            .name("lycoris-audio-assets".to_owned())
            .spawn(move || {
                run_loader(
                    &game_path,
                    primary_voice_source,
                    primary_voice_plan,
                    recording.as_ref(),
                    &delivery,
                    &demands,
                    &thread_cancel,
                    &thread_switch,
                    &thread_report,
                );
            })?;
        Ok(Self {
            demand,
            report,
            cancel,
            switch,
            handle: Some(handle),
        })
    }

    /// Read speech from `path` from now on — `None` is the game's own source —
    /// and forget every dialogue voice already read, so a page the producer
    /// declares fresh again is read from the new source rather than skipped.
    ///
    /// Returns at once: the source is opened on the loader's own thread, which
    /// takes the switch before it looks up the next demand. A spoken body it
    /// read from the old source is never delivered once this has been called;
    /// it is read again from the new one. Music and ordinary effects, and the
    /// recording tracks, are untouched.
    pub fn switch_primary_voice_source(&self, path: Option<PathBuf>, plan: VoicePlan) {
        *lock_switch(&self.switch) = Some((path, plan));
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
    game_path: &Path,
    primary_voice_source: Option<PathBuf>,
    primary_voice_plan: VoicePlan,
    recording: Option<&crate::audio_language::RecordingVoices>,
    delivery: &AssetDelivery,
    demands: &mpsc::Receiver<AssetDemand>,
    cancel: &AtomicBool,
    switch: &PrimarySwitch,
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
    let mut primary = PrimarySpeech::open(primary_voice_source, primary_voice_plan, report);
    // The tables are built in; preparation is cached and shared with movie
    // audio, so callbacks never do this work.
    let tables = match lycoris_audio::sac_tables::tables() {
        Ok(tables) => Some(tables),
        Err(error) => {
            amend(report, |held| {
                held.facts
                    .notes
                    .push(format!("the SAC reference tables did not load: {error}"));
            });
            None
        }
    };
    // The recording tracks' other-language source, opened here for the same
    // reason the first source is: it is not `Send`.
    let mut secondary = match recording {
        Some(recording) => match SecondaryVoiceSource::open(&recording.source) {
            Ok(source) => {
                let describe = source.describe();
                amend(report, |held| held.facts.notes.push(describe));
                Some((source, &recording.plans))
            }
            Err(error) => {
                amend(report, |held| {
                    held.facts.notes.push(format!(
                        "the recording tracks' voice source {} could not be opened: {error}; the \
                         tracks stay silent",
                        recording.source.display()
                    ));
                });
                None
            }
        },
        None => None,
    };
    let mut done: HashSet<(AssetKey, u32)> = HashSet::new();
    loop {
        let received = demands.recv_timeout(LOADER_POLL);
        // A live switch is taken before the demand is looked up in `done`. A
        // page the switch made fresh again was sent after the switch was
        // stored, so it is always seen here, never skipped as already read.
        let switched = lock_switch(switch).take();
        if let Some((selected, plan)) = switched {
            primary.switch(selected, plan, &mut done, report);
        }
        let demand = match received {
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
        // A fresh voice demand is answered on every recording track too: the
        // same alias, from the other release or the game's own source as the
        // track's plan says. A miss is a line that track does not voice, and
        // is named rather than dropped.
        if let (AssetKey::Voice(alias), Some((second, plans))) = (demand.key, secondary.as_mut()) {
            let event =
                match track_containers(second, plans, source.as_deref(), index.as_ref(), alias) {
                    Ok(containers) if containers.iter().any(Option::is_some) => {
                        AssetEvent::VoiceSecondary { alias, containers }
                    }
                    Ok(_) => AssetEvent::Unavailable {
                        key: AssetKey::VoiceSecondary(alias),
                        reason: "no recording track's source carries this alias; the tracks stay \
                             silent for this page"
                            .to_owned(),
                    },
                    Err(error) => AssetEvent::Unavailable {
                        key: AssetKey::VoiceSecondary(alias),
                        reason: format!("a recording track's voice could not be read: {error}"),
                    },
                };
            if let AssetEvent::VoiceSecondary { containers, .. } = &event {
                let bytes: u64 = containers.iter().flatten().map(|c| c.len() as u64).sum();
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
        loop {
            let started = Instant::now();
            let outcome = load_one_with_primary(
                source.as_deref(),
                index.as_ref(),
                tables.as_ref(),
                &demand,
                primary.routing_for(&demand),
            );
            let seconds = started.elapsed().as_secs_f64();
            // The switch lock is held across the delivery. A switch stored
            // while this was read is taken here and a spoken demand is read
            // again from the new source; one stored later finds this result
            // already in the inbox, ahead of any page it makes fresh again.
            let mut waiting = lock_switch(switch);
            let switched = if follows_primary(&demand) {
                waiting.take()
            } else {
                None
            };
            if let Some((selected, plan)) = switched {
                drop(waiting);
                primary.switch(selected, plan, &mut done, report);
                if demand.bank.is_none() {
                    done.insert((demand.key, demand.alias));
                }
                continue;
            }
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
            break;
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
            // The recording tracks are answered from the same `Voice` demand —
            // the page asks once and every track reads the same alias — so
            // this key never arrives as a demand of its own. It exists so a
            // delivery and a refusal can name the tracks they belong to.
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

/// Whether `demand` is read whole from the primary speech source.
///
/// A census of the disc's LIP/VSC entries shows every kind 1/2 entry is a character vocal
/// clip (one live sample/one-note sequence), not an ordinary SE bank.
fn spoken(demand: &AssetDemand) -> bool {
    matches!(
        demand.key,
        AssetKey::Voice(_) | AssetKey::FileSe { bank: -2 | -3, .. }
    ) || demand
        .bank
        .is_some_and(|bank| matches!(bank.source, BankSource::Battle { .. }))
}

/// The sound kind and alias a spoken `demand` reads, which name its speaker
/// (`lycoris_formats::voice_cast`): a story line (kind 3), a file vocal
/// (bank -2 is kind 1, -3 kind 2) or a battle voice bank (kind 0 or 4).
fn spoken_sound(demand: &AssetDemand) -> Option<(u32, u32)> {
    match demand.key {
        AssetKey::Voice(alias) => Some((3, alias)),
        AssetKey::FileSe { bank: -2, alias } => Some((1, alias)),
        AssetKey::FileSe { bank: -3, alias } => Some((2, alias)),
        _ => match demand.bank.map(|bank| bank.source) {
            Some(BankSource::Battle { kind, alias }) => Some((kind, alias)),
            _ => None,
        },
    }
}

/// Whether the primary speech source decides any of what `demand` reads: the
/// spoken assets, and an event vocal bank's replaced voice programs.
fn follows_primary(demand: &AssetDemand) -> bool {
    spoken(demand)
        || (matches!(demand.key, AssetKey::Bank(_))
            && matches!(
                demand.bank.map_or(BankSource::Event(demand.alias), |bank| bank.source),
                BankSource::Event(alias)
                    if crate::audio_language::EVENT_VOCAL_BANKS.contains(&alias)
            ))
}

/// Each recording track's container for one kind-3 alias: the other
/// release's when the track's plan gives the speaker to it, else the game's
/// own. Each source is read at most once.
fn track_containers(
    other: &mut SecondaryVoiceSource,
    plans: &[Option<VoicePlan>; RECORDING_LANES],
    own: Option<&dyn AssetSource>,
    index: Option<&SoundIndex>,
    alias: u32,
) -> io::Result<[Option<Vec<u8>>; RECORDING_LANES]> {
    let uses_other = plans
        .each_ref()
        .map(|plan| plan.as_ref().map(|plan| plan.uses_other(VOICE_KIND, alias)));
    let other = if uses_other.contains(&Some(true)) {
        other.container(alias)?.map(<[u8]>::to_vec)
    } else {
        None
    };
    let own = match (uses_other.contains(&Some(false)), own, index) {
        (true, Some(source), Some(index)) => read_sound_entry(source, index, VOICE_KIND, alias)?,
        _ => None,
    };
    Ok(uses_other.map(|uses_other| match uses_other? {
        true => other.clone(),
        false => own.clone(),
    }))
}

fn load_one_with_primary(
    source: Option<&dyn AssetSource>,
    index: Option<&SoundIndex>,
    tables: Option<&Arc<lycoris_formats::sac::decoder::Tables>>,
    demand: &AssetDemand,
    primary: Option<(Option<&dyn AssetSource>, Option<&SoundIndex>)>,
) -> Result<AssetEvent, String> {
    let (source, index) = if spoken(demand) {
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
            // Bank -2 -> kind 1, -3 -> kind 2; no voice base.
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
            "recording-track voice alias {alias} is read beside its first-lane demand, never as \
             a demand of its own"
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
