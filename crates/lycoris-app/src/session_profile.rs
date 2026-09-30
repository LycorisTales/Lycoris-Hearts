#![cfg_attr(not(any(debug_assertions, feature = "debug-ui")), allow(dead_code))]

use lycoris_core::{GameBuild, sha256::Sha256};
use lycoris_engine::{
    flags::EventFlags,
    game_state::{
        CONFIG_BYTES, EVENT_FLAG_WORDS, GLOBAL_EVENT_VALUES, InitializerReport,
        PersistentGameState, ReadySessionSeed, ReturnLocation, SeedEntry, SeedProvenance,
        SeedResources, SeedSource, SessionSeed,
    },
    inventory::ItemInfo,
    personal::{PERSONAL_BYTES, PERSONAL_COUNT, PersonalData, PersonalStore},
    profile::GameProfile,
    world::EventAssets,
};
use lycoris_formats::{
    datacenter,
    item_parameters::ItemParameters,
    save::{DecodedTitleSave, SaveLayout, TitleSave},
};
use lycoris_session_assets::{SourceAssets, session_initializer::InitializerAssets};
use std::{
    collections::BTreeMap,
    fs,
    io::{self, Read, Write},
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
};

const PROFILE_MAGIC: &[u8; 8] = b"RRPROF01";
const PROFILE_SCHEMA: u32 = 2;
const PROFILE_SUFFIX: &str = ".rrprofile";
const MAX_PROFILE_BYTES: u64 = 512 * 1024;
const MAX_STRING_BYTES: usize = 16 * 1024;
const MAX_PROFILE_NAME_CHARS: usize = 48;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum InitializerChoice {
    #[default]
    FreshDefaults,
    Import,
    BlankResearch,
}

impl InitializerChoice {
    pub fn label(self) -> &'static str {
        match self {
            Self::FreshDefaults => "Fresh defaults",
            Self::Import => "Import extracted title save",
            Self::BlankResearch => "Blank research state",
        }
    }
}

#[derive(Debug, Clone)]
pub struct LoadedInitializer {
    pub assets: InitializerAssets,
    pub build: GameBuild,
    pub revision: String,
}

#[derive(Debug, Clone)]
pub enum InitializerState {
    Idle,
    Loading,
    Ready(LoadedInitializer),
    Failed(String),
}

impl InitializerState {
    pub fn label(&self) -> String {
        match self {
            Self::Idle => "no source is attached".to_owned(),
            Self::Loading => "reading source-qualified title parameters…".to_owned(),
            Self::Ready(loaded) => format!(
                "ready · {:?} · source revision {}",
                loaded.build,
                short(&loaded.revision)
            ),
            Self::Failed(message) => format!("initializer unavailable: {message}"),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct SourceQualifier {
    path: PathBuf,
    build: GameBuild,
}

/// Application-owned profile lifetime and its explicit transition state.
pub struct SessionProfiles {
    source: Option<SourceQualifier>,
    initializer: Arc<Mutex<InitializerState>>,
    /// The read-only documents the Profile page lists first — Game start
    /// (fresh), Blank and, in a debug-ui build, Debug — produced once by the
    /// attach worker and cached on disk by source identity.
    presets: Arc<Mutex<crate::profile_model::PresetProfiles>>,
    profile: SessionSeed,
    continuation: Option<SessionSeed>,
    result: Option<Arc<ReadySessionSeed>>,
    /// The Profile workspace's document, bound to the next Play by name.
    /// `None` is the historical behaviour: the seed clone is used unchanged.
    next_play_profile: Option<(String, GameProfile)>,
    pub prompt_open: bool,
    pub choice: InitializerChoice,
    pub profile_name: String,
    pub status: String,
    pub edit_notes: Vec<String>,
    pub import_picker: Option<crate::source_picker::SourcePicker>,
}

impl Default for SessionProfiles {
    fn default() -> Self {
        Self {
            source: None,
            initializer: Arc::new(Mutex::new(InitializerState::Idle)),
            presets: Arc::new(Mutex::new(crate::profile_model::PresetProfiles {
                status: "attach a game source to see what a cutscene starts from".to_owned(),
                ..Default::default()
            })),
            profile: SessionSeed::Uninitialized,
            continuation: None,
            result: None,
            next_play_profile: None,
            prompt_open: false,
            choice: InitializerChoice::default(),
            profile_name: String::new(),
            status: "Select Play to initialize persistent event state.".to_owned(),
            edit_notes: Vec::new(),
            import_picker: None,
        }
    }
}

impl SessionProfiles {
    pub fn attach_source(&mut self, path: PathBuf, expected_build: GameBuild) {
        self.source = Some(SourceQualifier {
            path: path.clone(),
            build: expected_build,
        });
        self.profile = SessionSeed::Uninitialized;
        self.continuation = None;
        self.result = None;
        self.prompt_open = false;
        self.choice = InitializerChoice::FreshDefaults;
        self.edit_notes.clear();
        self.status = "Source changed; initialize a profile before Play.".to_owned();
        self.import_picker = None;

        let state = Arc::new(Mutex::new(InitializerState::Loading));
        self.initializer = Arc::clone(&state);
        let presets = Arc::new(Mutex::new(crate::profile_model::PresetProfiles {
            status: "working out what a cutscene starts from…".to_owned(),
            ..Default::default()
        }));
        self.presets = Arc::clone(&presets);
        let spawn = std::thread::Builder::new()
            .name("lycoris-session-initializer".to_owned())
            .spawn(move || {
                let outcome = (|| -> io::Result<LoadedInitializer> {
                    let (assets, build, revision) = SourceAssets::open(&path)?;
                    if build != expected_build {
                        return Err(io::Error::new(
                            io::ErrorKind::InvalidData,
                            format!(
                                "source build changed from {expected_build:?} to {build:?} while initializing"
                            ),
                        ));
                    }
                    let initializer = assets.session_initializer_assets()?;
                    Ok(LoadedInitializer {
                        assets: initializer,
                        build,
                        revision,
                    })
                })();
                // The read-only documents the Profile page lists are built on
                // this same worker, before the state is published, so the page
                // never has to run the title script on the UI thread.
                if let Ok(loaded) = &outcome {
                    let built = build_presets(loaded);
                    if let Ok(mut slot) = presets.lock() {
                        *slot = built;
                    }
                } else if let (Err(error), Ok(mut slot)) = (&outcome, presets.lock()) {
                    slot.status = format!("the game start could not be read: {error}");
                }
                if let Ok(mut slot) = state.lock() {
                    *slot = match outcome {
                        Ok(loaded) => InitializerState::Ready(loaded),
                        Err(error) => InitializerState::Failed(error.to_string()),
                    };
                }
            });
        if let Err(error) = spawn
            && let Ok(mut slot) = self.initializer.lock()
        {
            *slot = InitializerState::Failed(format!(
                "the session-initializer worker could not start: {error}"
            ));
        }
    }

    pub fn initializer_state(&self) -> InitializerState {
        self.initializer
            .lock()
            .map(|state| state.clone())
            .unwrap_or_else(|_| InitializerState::Failed("initializer state is unavailable".into()))
    }

    pub fn is_initialized(&self) -> bool {
        self.profile.ready().is_some()
    }

    pub fn invalidate_after_runtime_source_mismatch(&mut self, reason: &str) {
        let Some(source) = self.source.clone() else {
            self.profile = SessionSeed::Uninitialized;
            self.status = format!("Profile invalidated: {reason}");
            return;
        };
        self.attach_source(source.path, source.build);
        self.status = format!("Profile invalidated because the source changed: {reason}");
        self.prompt_open = true;
    }

    /// Play opens the one-time initializer only for the distinct
    /// `SessionSeed::Uninitialized` state. A selected event is not started by
    /// this operation.
    pub fn request_play(&mut self) -> bool {
        if self.is_initialized() {
            true
        } else {
            self.prompt_open = true;
            false
        }
    }

    pub fn initialize(&mut self, choice: InitializerChoice) -> io::Result<()> {
        let loaded = match self.initializer_state() {
            InitializerState::Ready(loaded) => loaded,
            InitializerState::Loading => {
                return Err(io::Error::new(
                    io::ErrorKind::WouldBlock,
                    "the source-qualified initializer is still loading",
                ));
            }
            InitializerState::Failed(message) => return Err(io::Error::other(message)),
            InitializerState::Idle => {
                return Err(io::Error::new(
                    io::ErrorKind::NotFound,
                    "no source is attached",
                ));
            }
        };
        let seed = dispatch_initializer(choice, &loaded.assets)?;
        self.install_profile(seed, format!("initialized from {}", choice.label()))
    }

    pub fn begin_import(&mut self) -> io::Result<()> {
        if self.import_picker.is_some() {
            return Ok(());
        }
        let initial = self
            .source
            .as_ref()
            .map(|source| source.path.as_path())
            .unwrap_or_else(|| Path::new("."));
        self.import_picker = Some(crate::source_picker::SourcePicker::open(
            initial,
            crate::source_picker::SourceKind::TitleSave,
        )?);
        Ok(())
    }

    pub fn poll_import(&mut self) -> Option<io::Result<bool>> {
        let result = self
            .import_picker
            .as_mut()
            .and_then(|picker| picker.poll())?;
        self.import_picker = None;
        Some(match result {
            Ok(None) => Ok(false),
            Err(error) => Err(error),
            Ok(Some(path)) => self.import_path(&path).map(|()| true),
        })
    }

    fn import_path(&mut self, path: &Path) -> io::Result<()> {
        let metadata = fs::metadata(path)?;
        if !usize::try_from(metadata.len())
            .ok()
            .is_some_and(|size| SaveLayout::for_size(size).is_some())
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!(
                    "imported title payload has an unsupported extent: {} bytes",
                    metadata.len()
                ),
            ));
        }
        let bytes = fs::read(path)?;
        let loaded = self.loaded_initializer()?;
        let seed = decode_import_payload(&loaded.assets, &bytes)?;
        self.install_profile(
            seed,
            format!("imported extracted title payload {}", path.display()),
        )
    }

    fn loaded_initializer(&self) -> io::Result<LoadedInitializer> {
        match self.initializer_state() {
            InitializerState::Ready(loaded) => Ok(loaded),
            InitializerState::Loading => Err(io::Error::new(
                io::ErrorKind::WouldBlock,
                "the source-qualified initializer is still loading",
            )),
            InitializerState::Failed(message) => Err(io::Error::other(message)),
            InitializerState::Idle => Err(io::Error::new(
                io::ErrorKind::NotFound,
                "no source is attached",
            )),
        }
    }

    fn install_profile(&mut self, seed: SessionSeed, note: String) -> io::Result<()> {
        self.validate_seed(&seed)?;
        self.profile = seed;
        self.continuation = None;
        self.result = None;
        self.prompt_open = false;
        self.status = note;
        self.edit_notes.clear();
        Ok(())
    }

    fn validate_seed(&self, seed: &SessionSeed) -> io::Result<()> {
        let ready = seed.ready().ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::InvalidInput,
                "viewer profile is uninitialized",
            )
        })?;
        let loaded = self.loaded_initializer()?;
        validate_qualification(ready, &loaded)
    }

    pub fn seed_for_play(&self) -> io::Result<SessionSeed> {
        let seed = self.continuation.as_ref().unwrap_or(&self.profile);
        self.validate_seed(seed)?;
        let mut seed = seed.clone();
        let Some((name, profile)) = self.next_play_profile.as_ref() else {
            return Ok(seed);
        };
        let ready = seed.ready_mut().ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::InvalidInput,
                "viewer profile is uninitialized",
            )
        })?;
        // `validate` runs first inside `apply`, so a refused profile leaves the
        // clone untouched and Play reports the engine's own bound rather than
        // starting a half-applied world.
        let applied = profile
            .apply(&mut ready.state)
            .map_err(|error| io::Error::new(error.kind(), format!("profile {name}: {error}")))?;

        eprintln!(
            "profile {name} applied to the next Play: {}",
            crate::profile_model::summarize(&applied)
        );
        Ok(seed)
    }

    /// Bind an edited profile document to the next Play, or clear the binding.
    ///
    /// Nothing about the running session or the selected base seed changes: the
    /// document is applied to the *clone* [`Self::seed_for_play`] hands to a new
    /// request, which is the same place `--profile` applies it on the command
    /// line.
    pub fn bind_next_play_profile(&mut self, bound: Option<(String, GameProfile)>) {
        self.next_play_profile = bound;
    }

    /// What the next Play will apply, if anything.
    #[must_use]
    pub fn next_play_profile_name(&self) -> Option<&str> {
        self.next_play_profile
            .as_ref()
            .map(|(name, _)| name.as_str())
    }

    pub fn profile_ready(&self) -> Option<&ReadySessionSeed> {
        self.profile.ready()
    }

    /// The read-only documents the Profile page lists before the saved files.
    ///
    /// Held behind the attach worker's lock, so this hands back a clone; the
    /// page pulls it once and keeps it rather than cloning a 994-row document
    /// every frame ([`crate::profile_tab::ProfileTab::sync_presets`]).
    pub fn presets(&self) -> crate::profile_model::PresetProfiles {
        self.presets
            .lock()
            .map(|presets| presets.clone())
            .unwrap_or_default()
    }

    /// Which profile the next Play starts from, in the page's own words.
    ///
    /// This is the *base*: what `seed_for_play` clones before any bound
    /// document is applied on top of it. A session that has not been
    /// initialized yet will use Game start, because that is
    /// [`InitializerChoice::default`].
    #[must_use]
    pub fn base_profile_display(&self) -> &'static str {
        let Some(ready) = self.profile.ready() else {
            return match self.choice {
                InitializerChoice::BlankResearch => crate::profile_model::Preset::Blank.display(),
                InitializerChoice::Import => "an imported save",
                InitializerChoice::FreshDefaults => {
                    crate::profile_model::Preset::GameStart.display()
                }
            };
        };
        match ready.provenance.source {
            SeedSource::FreshR1 => crate::profile_model::Preset::GameStart.display(),
            SeedSource::Blank => crate::profile_model::Preset::Blank.display(),
            SeedSource::DebugR2 => crate::profile_model::Preset::Debug.display(),
            SeedSource::Imported => "an imported save",
            SeedSource::NewGame => "a new game",
            SeedSource::NormalSave => "an ordinary save",
        }
    }

    /// Retain a runtime result without modifying the selected profile. This is
    /// the app half of the console's persistent/config split: an event changes
    /// the running copy, while Save/Commit is a separate owner action.
    pub fn observe_result(&mut self, result: Arc<ReadySessionSeed>) {
        self.result = Some(result);
    }

    pub fn has_result(&self) -> bool {
        self.result.is_some()
    }

    pub fn continue_from_result(&mut self) -> io::Result<()> {
        let result = self.result.as_ref().ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::NotFound,
                "no paused or completed result is available",
            )
        })?;
        let result = SessionSeed::Ready(Box::new((**result).clone()));
        self.validate_seed(&result)?;
        self.continuation = Some(result);
        self.status = "Next Play will continue from the captured runtime result.".to_owned();
        Ok(())
    }

    pub fn commit_result(&mut self) -> io::Result<()> {
        let result = self.result.as_ref().ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::NotFound,
                "no paused or completed result is available",
            )
        })?;
        let result = SessionSeed::Ready(Box::new((**result).clone()));
        self.validate_seed(&result)?;
        self.profile = result;
        self.continuation = None;
        self.status = "Runtime result committed to the in-memory viewer profile.".to_owned();
        self.edit_notes
            .push("explicit Commit to profile replaced the base seed".to_owned());
        Ok(())
    }

    pub fn discard_continuation(&mut self) {
        self.continuation = None;
        self.status = "Next Play will clone the base viewer profile.".to_owned();
    }

    fn edit_ready(&mut self) -> io::Result<&mut ReadySessionSeed> {
        self.continuation = None;
        self.profile.ready_mut().ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::InvalidInput,
                "initialize a viewer profile first",
            )
        })
    }

    pub fn edit_current_character(&mut self, character: u16) -> io::Result<()> {
        validate_character(character)?;
        let ready = self.edit_ready()?;
        if ready.state.people.get(u32::from(character)).is_none() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "current character has no personal record",
            ));
        }
        ready.state.config.set_current_character(character);
        self.edit_notes
            .push(format!("current character set to personal ID {character}"));
        Ok(())
    }

    pub fn edit_party(&mut self, party: [u16; 5]) -> io::Result<()> {
        if party.iter().any(|character| *character > 304) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "party IDs must be 0 (empty) or 1..=304",
            ));
        }
        let ready = self.edit_ready()?;
        ready.state.config.set_party(party);
        self.edit_notes.push(format!("party set to {party:?}"));
        Ok(())
    }

    pub fn edit_money(&mut self, character: u16, money: u32) -> io::Result<()> {
        validate_character(character)?;
        if money > 99_999_999 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "Money must be in 0..=99,999,999",
            ));
        }
        let ready = self.edit_ready()?;
        let person = ready
            .state
            .people
            .get_mut(u32::from(character))
            .ok_or_else(|| {
                io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "character has no personal record",
                )
            })?;
        person.set_money(money);
        self.edit_notes
            .push(format!("personal ID {character} Money set to {money}"));
        Ok(())
    }

    pub fn edit_world_clock(&mut self, ticks: i32) -> io::Result<()> {
        let ready = self.edit_ready()?;
        let mut clock = ready.state.config.world_clock();
        clock.counters[usize::from(clock.selected & 1)] = ticks;
        ready.state.config.set_world_clock(clock);
        self.edit_notes
            .push(format!("selected world clock set to raw counter {ticks}"));
        Ok(())
    }

    pub fn edit_equipment(
        &mut self,
        character: u16,
        item: u16,
        expected_kind: u8,
        quantity: u8,
    ) -> io::Result<()> {
        validate_character(character)?;
        if !matches!(expected_kind, 1..=3) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "equipment kind must be weapon 1, outfit 2, or accessory 3",
            ));
        }
        let source = self
            .source
            .clone()
            .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "no source is attached"))?;
        let ready = self.edit_ready()?;
        let table = ItemParameters::parse(&ready.resources.item_parameters, 1024)?;
        let parameter = table.record(u32::from(item))?;
        if !parameter.equippable() || parameter.kind() != expected_kind {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                format!("item {item} is not an equippable source item of kind {expected_kind}"),
            ));
        }
        let modeling = parameter.modeling_value();
        if modeling == 0 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                format!("item {item} has no source modeling value"),
            ));
        }
        if expected_kind == 1 && !(3001..=3186).contains(&u32::from(modeling)) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                format!("weapon item {item} names out-of-range entity {modeling}"),
            ));
        }
        validate_source_model(&source, ready, character, expected_kind, modeling)?;
        let person = ready
            .state
            .people
            .get_mut(u32::from(character))
            .ok_or_else(|| {
                io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "character has no personal record",
                )
            })?;
        edit_existing_bank(&mut person.inventory, &table, item, expected_kind, quantity)?;
        if expected_kind == 2 && quantity != 0 {
            person.set_armor_model(modeling as u8);
        }
        self.edit_notes.push(format!(
            "personal ID {character}: item {item} kind {expected_kind}, quantity {quantity}, equipped"
        ));
        Ok(())
    }

    pub fn save_named(&mut self) -> io::Result<PathBuf> {
        let ready = self.profile.ready().ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::InvalidInput,
                "initialize a viewer profile first",
            )
        })?;
        self.validate_seed(&self.profile)?;
        let path = profile_path(&self.profile_name)?;
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        let bytes = encode_profile(ready)?;
        let mut file = fs::File::create(&path)?;
        file.write_all(&bytes)?;
        file.flush()?;
        self.status = format!("saved viewer profile {}", path.display());
        Ok(path)
    }

    pub fn load_named(&mut self) -> io::Result<PathBuf> {
        let path = profile_path(&self.profile_name)?;
        let metadata = fs::metadata(&path)?;
        if metadata.len() > MAX_PROFILE_BYTES {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "viewer profile exceeds its byte budget",
            ));
        }
        let mut bytes = Vec::new();
        fs::File::open(&path)?
            .take(MAX_PROFILE_BYTES + 1)
            .read_to_end(&mut bytes)?;
        let loaded = self.loaded_initializer()?;
        let seed = decode_profile(&bytes, &loaded)?;
        self.install_profile(seed, format!("loaded viewer profile {}", path.display()))?;
        Ok(path)
    }

    pub fn named_profiles(&self) -> Vec<String> {
        let Some(directory) = profiles_dir() else {
            return Vec::new();
        };
        let Ok(entries) = fs::read_dir(directory) else {
            return Vec::new();
        };
        let mut names: Vec<String> = entries
            .filter_map(Result::ok)
            .filter_map(|entry| {
                let path = entry.path();
                (path.extension().and_then(|value| value.to_str()) == Some(&PROFILE_SUFFIX[1..]))
                    .then(|| path.file_stem()?.to_str().map(str::to_owned))
                    .flatten()
            })
            .collect();
        names.sort();
        names.truncate(64);
        names
    }

    pub fn provenance_lines(&self) -> Vec<String> {
        let Some(ready) = self.profile.ready() else {
            return vec!["uninitialized".to_owned()];
        };
        let mut lines = vec![
            format!(
                "origin {} · build {:?} · source revision {}",
                seed_source_label(ready.provenance.source),
                ready.provenance.build,
                short(&ready.provenance.source_revision)
            ),
            format!(
                "item table {} · character table {}",
                short(&ready.provenance.item_parameters_sha256),
                ready
                    .provenance
                    .character_parameters_sha256
                    .as_deref()
                    .map(short)
                    .unwrap_or("not used")
            ),
        ];
        if let Some(save) = ready.provenance.imported_save_sha256.as_deref() {
            lines.push(format!("imported title payload {}", short(save)));
        }
        lines.push(ready.initializer.note.clone());
        if self.continuation.is_some() {
            lines.push("next Play source: explicit runtime continuation".to_owned());
        } else {
            lines.push("next Play source: base viewer profile".to_owned());
        }
        lines
    }

    pub fn equipment_lines(&self, character: u16) -> io::Result<Vec<String>> {
        validate_character(character)?;
        let ready = self.profile.ready().ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::InvalidInput,
                "initialize a viewer profile first",
            )
        })?;
        let person = ready
            .state
            .people
            .get(u32::from(character))
            .ok_or_else(|| {
                io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "character has no personal record",
                )
            })?;
        let table = ItemParameters::parse(&ready.resources.item_parameters, 1024)?;
        let mut rows: BTreeMap<(u8, u16), (u32, u32, u16)> = BTreeMap::new();
        for entry in person.inventory.entries() {
            let parameter = table.record(u32::from(entry.item()))?;
            if !matches!(parameter.kind(), 1..=3) {
                continue;
            }
            let row = rows.entry((parameter.kind(), entry.item())).or_insert((
                0,
                0,
                parameter.modeling_value(),
            ));
            row.0 = row.0.saturating_add(u32::from(entry.0[2]));
            row.1 = row.1.saturating_add(u32::from(entry.0[3] & 1));
        }
        Ok(rows
            .into_iter()
            .map(|((kind, item), (quantity, equipped, model))| {
                format!(
                    "kind {kind} · item {item} · quantity {quantity} · equipped {equipped} · model {model}"
                )
            })
            .collect())
    }
}

fn validate_character(character: u16) -> io::Result<()> {
    if !(1..=304).contains(&character) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "character must be a personal ID in 1..=304",
        ));
    }
    Ok(())
}

/// Build the Profile page's read-only documents for one attached source.
///
/// **Game start (fresh)** is the expensive one: it needs the source, because it
/// is the engine's own start-up — disc file 18 copied into all 305 records and
/// event 800/2 executed — captured as a profile document, exactly what
/// `profile-report --write-profile` writes on the command line. So it is
/// produced **once per source, on attach**, and cached under the config
/// directory keyed by the source's identity
/// ([`crate::profile_model::source_identity`]); a later run with the same disc
/// reads the file back instead of running the script again. A different disc
/// has a different identity and therefore a different cache file, so a cached
/// document can never be shown for a source it did not come from.
fn build_presets(loaded: &LoadedInitializer) -> crate::profile_model::PresetProfiles {
    use crate::profile_model as model;
    let identity = model::source_identity(&format!("{:?}", loaded.build), &loaded.revision);
    let mut presets = model::PresetProfiles {
        identity: identity.clone(),
        // Names and item kinds come from the shipped tables, not from a
        // running session, so the page can name a character and say what an
        // item is before anything has been played.
        // The roster comes from the same provider the item and enemy names do,
        // so the page has one source for every written name; a source without
        // the tables falls back to the local decode of the same `+0x2C` field.
        roster: match loaded.assets.names() {
            Some(names) => (0..u32::try_from(names.character_count()).unwrap_or(0))
                .map(|character| {
                    names
                        .character_name(character)
                        .unwrap_or_default()
                        .to_owned()
                })
                .collect(),
            None => model::roster_names(loaded.assets.character_parameters()),
        },
        item_parameters: Some(std::sync::Arc::from(loaded.assets.item_parameters())),
        names: loaded.assets.names().cloned(),
        ..Default::default()
    };
    presets.blank = loaded
        .assets
        .blank()
        .ok()
        .and_then(|seed| seed.ready().map(|ready| GameProfile::capture(&ready.state)));
    if crate::shell::DEBUG_UI {
        presets.debug = loaded
            .assets
            .debug_r2_executed()
            .ok()
            .and_then(|(seed, _)| seed.ready().map(|ready| GameProfile::capture(&ready.state)));
    }
    if let Some(cached) = model::load_cached_game_start(&identity) {
        presets.game_start = Some(cached);
        presets.status = "the game start was read back from this viewer's own cache".to_owned();
        return presets;
    }
    match game_start_document(loaded) {
        Ok((captured, note)) => {
            presets.status = match model::store_cached_game_start(&identity, &captured) {
                Ok(_) => "read from the game and kept for next time".to_owned(),
                Err(error) => format!("read from the game; it could not be kept: {error}"),
            };
            if let Some(note) = note {
                presets.status = format!("{}; {note}", presets.status);
            }
            presets.game_start = Some(captured);
        }
        Err(error) => presets.status = format!("the game start could not be read: {error}"),
    }
    presets
}

/// The **Game start (fresh)** document itself, with no cache in the way: the
/// engine's own start-up captured as a profile.
///
/// This is the same [`GameProfile::capture`] of the same seed that
/// [`dispatch_initializer`] hands Play, which is what makes the page's numbers
/// and the session's applied seed one thing rather than two.
fn game_start_document(loaded: &LoadedInitializer) -> io::Result<(GameProfile, Option<String>)> {
    let (seed, note) = fresh_seed(&loaded.assets)?;
    let ready = seed
        .ready()
        .ok_or_else(|| io::Error::other("the game's start-up produced no state"))?;
    let mut captured = GameProfile::capture(&ready.state);
    captured.note = "the state a new game starts from".to_owned();
    Ok((captured, note))
}

pub fn fresh_seed(assets: &InitializerAssets) -> io::Result<(SessionSeed, Option<String>)> {
    match assets.fresh_r1_executed() {
        Ok((seed, _report)) => Ok((seed, None)),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok((
            assets.fresh_r1()?,
            Some(format!(
                "this source cannot run the game's own start-up script, so the game start is the \
                 recorded subset only: {error}"
            )),
        )),
        Err(error) => Err(error),
    }
}

fn dispatch_initializer(
    choice: InitializerChoice,
    assets: &InitializerAssets,
) -> io::Result<SessionSeed> {
    match choice {
        InitializerChoice::FreshDefaults => fresh_seed(assets).map(|(seed, _note)| seed),
        InitializerChoice::BlankResearch => assets.blank(),
        InitializerChoice::Import => Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "choose an extracted title payload for Import",
        )),
    }
}

fn decode_import_payload(assets: &InitializerAssets, payload: &[u8]) -> io::Result<SessionSeed> {
    if SaveLayout::for_size(payload.len()).is_none() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "import requires an extracted current-format title payload",
        ));
    }
    if let Ok(decoded) = DecodedTitleSave::parse(payload) {
        return assets.imported(&decoded);
    }
    let decoded = TitleSave::decode(payload).map_err(|error| {
        io::Error::new(
            io::ErrorKind::InvalidData,
            format!(
                "title payload is neither validated decoded data nor the supported encoded version-5 format: {error}"
            ),
        )
    })?;
    let parsed = DecodedTitleSave::parse(decoded.bytes())?;
    assets.imported(&parsed)
}

fn validate_qualification(seed: &ReadySessionSeed, loaded: &LoadedInitializer) -> io::Result<()> {
    validate_profile_build(seed, loaded)?;
    if seed.provenance.source_revision != loaded.revision {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "viewer profile source revision does not match the attached source; reinitialize it",
        ));
    }
    validate_profile_tables(seed, loaded)
}

fn validate_portable_qualification(
    seed: &ReadySessionSeed,
    loaded: &LoadedInitializer,
) -> io::Result<()> {
    validate_profile_build(seed, loaded)?;
    validate_profile_tables(seed, loaded)
}

fn validate_profile_build(seed: &ReadySessionSeed, loaded: &LoadedInitializer) -> io::Result<()> {
    if seed.provenance.build != loaded.build {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "viewer profile build does not match the attached source",
        ));
    }
    Ok(())
}

fn validate_profile_tables(seed: &ReadySessionSeed, loaded: &LoadedInitializer) -> io::Result<()> {
    let item_hash = Sha256::digest_hex(loaded.assets.item_parameters());
    if seed.provenance.item_parameters_sha256 != item_hash
        || Sha256::digest_hex(&seed.resources.item_parameters) != item_hash
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "viewer profile item table does not match this source",
        ));
    }
    if let Some(expected) = seed.provenance.character_parameters_sha256.as_deref()
        && expected != Sha256::digest_hex(loaded.assets.character_parameters())
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "viewer profile character table does not match this source",
        ));
    }
    Ok(())
}

fn validate_source_model(
    source: &SourceQualifier,
    seed: &ReadySessionSeed,
    character: u16,
    kind: u8,
    modeling: u16,
) -> io::Result<()> {
    let entity = if kind == 2 {
        u32::from(character)
    } else {
        u32::from(modeling)
    };
    let location = datacenter::entity_lookup(entity).ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("source has no data-center entity {entity}"),
        )
    })?;
    let selector = (kind == 2).then_some(modeling as u8);
    let (mut assets, build, revision) = SourceAssets::open(&source.path)?;
    if build != source.build
        || build != seed.provenance.build
        || revision != seed.provenance.source_revision
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "source changed while validating equipment; reinitialize the viewer profile",
        ));
    }
    let _ = assets.package_facts_for(location.disk, selector)?;
    let found = assets
        .model_packages()
        .iter()
        .any(|row| row.disk == location.disk.0 && row.selector == selector);
    if !found {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            if kind == 2 {
                format!(
                    "outfit selector {modeling} is not a nonempty kind-0 model for character {character}"
                )
            } else {
                format!("equipment entity {entity} has no source model")
            },
        ));
    }
    Ok(())
}

fn edit_existing_bank(
    inventory: &mut lycoris_engine::inventory::PersonalInventory,
    table: &ItemParameters<'_>,
    item: u16,
    kind: u8,
    quantity: u8,
) -> io::Result<()> {
    let in_first = inventory.first.iter().any(|row| row.item() == item);
    let in_second = inventory.second.iter().any(|row| row.item() == item);
    if !in_first && !in_second {
        return Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "item is absent; its native special/normal inventory-bank predicate is unresolved",
        ));
    }
    if kind != 3 {
        for row in inventory.first.iter_mut().chain(&mut inventory.second) {
            if row.item() == 0 {
                continue;
            }
            if table.record(u32::from(row.item()))?.kind() == kind {
                row.0[3] &= !1;
            }
        }
    }
    if in_first {
        repack_bank(&mut inventory.first, item, quantity)?;
        mark_first_equipped(&mut inventory.first, item);
    } else {
        repack_bank(&mut inventory.second, item, quantity)?;
        mark_first_equipped(&mut inventory.second, item);
    }
    Ok(())
}

fn repack_bank<const N: usize>(
    bank: &mut [ItemInfo; N],
    item: u16,
    quantity: u8,
) -> io::Result<()> {
    let mut rows: Vec<ItemInfo> = bank
        .iter()
        .take_while(|row| row.item() != 0)
        .copied()
        .filter(|row| row.item() != item)
        .collect();
    let add = usize::from(quantity);
    if rows.len().saturating_add(add) > N {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("quantity needs {add} slots but this native bank has only {N}"),
        ));
    }
    for _ in 0..add {
        let [low, high] = item.to_le_bytes();
        rows.push(ItemInfo([low, high, 1, 0]));
    }
    bank.fill(ItemInfo([0; 4]));
    for (target, row) in bank.iter_mut().zip(rows) {
        *target = row;
    }
    Ok(())
}

fn mark_first_equipped<const N: usize>(bank: &mut [ItemInfo; N], item: u16) {
    if let Some(row) = bank.iter_mut().find(|row| row.item() == item) {
        row.0[3] |= 1;
    }
}

fn profiles_dir() -> Option<PathBuf> {
    crate::config::config_dir().map(|directory| directory.join("profiles"))
}

fn profile_path(name: &str) -> io::Result<PathBuf> {
    let name = name.trim();
    if name.is_empty()
        || name.chars().count() > MAX_PROFILE_NAME_CHARS
        || name.starts_with('.')
        || !name.chars().all(|character| {
            character.is_ascii_alphanumeric() || matches!(character, ' ' | '-' | '_')
        })
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "viewer profile name must be 1..=48 ASCII letters, digits, spaces, '-' or '_'",
        ));
    }
    let directory = profiles_dir().ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::NotFound,
            "no application config directory is available",
        )
    })?;
    Ok(directory.join(format!("{name}{PROFILE_SUFFIX}")))
}

pub(crate) fn encode_profile(seed: &ReadySessionSeed) -> io::Result<Vec<u8>> {
    let mut out = Vec::new();
    out.extend_from_slice(PROFILE_MAGIC);
    push_u32(&mut out, PROFILE_SCHEMA);
    push_string(&mut out, env!("CARGO_PKG_VERSION"))?;
    out.push(encode_seed_source(seed.provenance.source));
    out.push(encode_build(seed.provenance.build));
    // Extracted sources contain one metadata record per disc file, often
    // exceeding the bounded text field. Preserve exact identity through its
    // digest instead of serializing or truncating the entire listing.
    push_string(
        &mut out,
        &Sha256::digest_hex(seed.provenance.source_revision.as_bytes()),
    )?;
    push_optional_string(
        &mut out,
        seed.provenance.character_parameters_sha256.as_deref(),
    )?;
    push_string(&mut out, &seed.provenance.item_parameters_sha256)?;
    push_optional_string(&mut out, seed.provenance.imported_save_sha256.as_deref())?;
    push_optional_u32(&mut out, seed.entry.active_map);
    match seed.entry.return_location {
        Some(location) => {
            out.push(1);
            push_u32(&mut out, location.map);
            for component in location.position {
                push_u32(&mut out, component as u32);
            }
        }
        None => out.push(0),
    }
    out.extend_from_slice(&seed.entry.global_status.to_le_bytes());
    for word in seed.entry.hero_position {
        push_u32(&mut out, word);
    }
    for word in seed.entry.hero_posture {
        push_u32(&mut out, word);
    }
    push_u32(
        &mut out,
        u32::try_from(seed.initializer.fixed_flag_writes).map_err(io::Error::other)?,
    );
    push_u32(
        &mut out,
        u32::try_from(seed.initializer.jack_inventory_rows).map_err(io::Error::other)?,
    );
    out.push(u8::from(
        seed.initializer.unresolved_other_character_branches,
    ));
    push_string(&mut out, &seed.initializer.note)?;
    out.extend_from_slice(seed.state.config.bytes());
    for word in seed.state.flags.words() {
        push_u32(&mut out, *word);
    }
    for word in seed.state.global_values {
        push_u32(&mut out, word);
    }
    for person in seed.state.people.iter() {
        out.extend_from_slice(&person.to_bytes());
    }
    push_u32(
        &mut out,
        u32::try_from(seed.resources.item_parameters.len()).map_err(io::Error::other)?,
    );
    out.extend_from_slice(&seed.resources.item_parameters);
    if out.len() as u64 > MAX_PROFILE_BYTES {
        return Err(io::Error::other("viewer profile exceeds its byte budget"));
    }
    Ok(out)
}

pub(crate) fn decode_profile(bytes: &[u8], loaded: &LoadedInitializer) -> io::Result<SessionSeed> {
    decode_profile_inner(bytes, loaded, true)
}

/// Decode a seed embedded in a lycostate against an equivalent source at a
/// different locator. Immutable parameter hashes still have to match; only the
/// path/timestamp revision is rebound so the fresh local session can start.
pub(crate) fn decode_profile_for_restore(
    bytes: &[u8],
    loaded: &LoadedInitializer,
) -> io::Result<SessionSeed> {
    let mut seed = decode_profile_inner(bytes, loaded, false)?;
    if let Some(ready) = seed.ready_mut() {
        ready
            .provenance
            .source_revision
            .clone_from(&loaded.revision);
    }
    Ok(seed)
}

fn decode_profile_inner(
    bytes: &[u8],
    loaded: &LoadedInitializer,
    require_revision: bool,
) -> io::Result<SessionSeed> {
    if bytes.len() as u64 > MAX_PROFILE_BYTES {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "viewer profile exceeds its byte budget",
        ));
    }
    let mut reader = ProfileReader::new(bytes);
    if reader.take(PROFILE_MAGIC.len())? != PROFILE_MAGIC {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "viewer profile magic mismatch",
        ));
    }
    let schema = reader.u32()?;
    if !matches!(schema, 1 | PROFILE_SCHEMA) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "viewer profile schema is unsupported",
        ));
    }
    if reader.string()? != env!("CARGO_PKG_VERSION") {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "viewer profile was written by a different application build",
        ));
    }
    let source = decode_seed_source(reader.u8()?)?;
    let build = decode_build(reader.u8()?)?;
    let encoded_revision = reader.string()?;
    let source_revision = if schema == 1 {
        encoded_revision
    } else {
        if encoded_revision.len() != 64 || !encoded_revision.bytes().all(|b| b.is_ascii_hexdigit())
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "viewer profile source revision digest is invalid",
            ));
        }
        if require_revision && encoded_revision != Sha256::digest_hex(loaded.revision.as_bytes()) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "viewer profile source revision does not match the attached source; reinitialize it",
            ));
        }
        // Restore always binds the original seed to the currently validated
        // local source. Portable restore still checks build and table hashes.
        loaded.revision.clone()
    };
    let character_parameters_sha256 = reader.optional_string()?;
    let item_parameters_sha256 = reader.string()?;
    let imported_save_sha256 = reader.optional_string()?;
    let active_map = reader.optional_u32()?;
    let return_location = if reader.u8()? == 0 {
        None
    } else {
        Some(ReturnLocation {
            map: reader.u32()?,
            position: [
                reader.u32()? as i32,
                reader.u32()? as i32,
                reader.u32()? as i32,
            ],
        })
    };
    let global_status = reader.u64()?;
    let hero_position = [reader.u32()?, reader.u32()?, reader.u32()?, reader.u32()?];
    let hero_posture = [reader.u32()?, reader.u32()?, reader.u32()?, reader.u32()?];
    let fixed_flag_writes = usize::try_from(reader.u32()?).map_err(io::Error::other)?;
    let jack_inventory_rows = usize::try_from(reader.u32()?).map_err(io::Error::other)?;
    let unresolved_other_character_branches = reader.u8()? != 0;
    let note = reader.string()?;
    let config = lycoris_engine::game_state::ConfigState::from_bytes(reader.take(CONFIG_BYTES)?)?;
    let mut flag_words = [0u32; EVENT_FLAG_WORDS];
    for word in &mut flag_words {
        *word = reader.u32()?;
    }
    let mut global_values = [0u32; GLOBAL_EVENT_VALUES];
    for word in &mut global_values {
        *word = reader.u32()?;
    }
    let mut people = PersonalStore::cleared()?;
    for character in 0..PERSONAL_COUNT {
        let person = PersonalData::from_bytes(reader.take(PERSONAL_BYTES)?)?;
        let target = people.get_mut(character as u32).ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::InvalidData,
                "viewer profile personal index overflow",
            )
        })?;
        *target = person;
    }
    let item_bytes = usize::try_from(reader.u32()?).map_err(io::Error::other)?;
    let item_parameters: Arc<[u8]> = Arc::from(reader.take(item_bytes)?.to_vec());
    if !reader.finished() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "viewer profile has trailing bytes",
        ));
    }
    let seed = SessionSeed::Ready(Box::new(ReadySessionSeed {
        provenance: SeedProvenance {
            source,
            build,
            source_revision,
            character_parameters_sha256,
            item_parameters_sha256,
            imported_save_sha256,
        },
        state: PersistentGameState {
            flags: EventFlags::from_words(flag_words),
            global_values,
            config,
            people,
        },
        resources: SeedResources { item_parameters },
        entry: SeedEntry {
            active_map,
            return_location,
            global_status,
            hero_position,
            hero_posture,
        },
        initializer: InitializerReport {
            fixed_flag_writes,
            jack_inventory_rows,
            unresolved_other_character_branches,
            note,
        },
    }));
    if let Some(ready) = seed.ready() {
        if require_revision {
            validate_qualification(ready, loaded)?;
        } else {
            validate_portable_qualification(ready, loaded)?;
        }
    }
    Ok(seed)
}

fn push_u32(out: &mut Vec<u8>, value: u32) {
    out.extend_from_slice(&value.to_le_bytes());
}

fn push_optional_u32(out: &mut Vec<u8>, value: Option<u32>) {
    match value {
        Some(value) => {
            out.push(1);
            push_u32(out, value);
        }
        None => out.push(0),
    }
}

fn push_string(out: &mut Vec<u8>, value: &str) -> io::Result<()> {
    if value.len() > MAX_STRING_BYTES {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "viewer profile string exceeds its byte budget",
        ));
    }
    push_u32(out, u32::try_from(value.len()).map_err(io::Error::other)?);
    out.extend_from_slice(value.as_bytes());
    Ok(())
}

fn push_optional_string(out: &mut Vec<u8>, value: Option<&str>) -> io::Result<()> {
    match value {
        Some(value) => {
            out.push(1);
            push_string(out, value)
        }
        None => {
            out.push(0);
            Ok(())
        }
    }
}

fn encode_seed_source(source: SeedSource) -> u8 {
    match source {
        SeedSource::Blank => 0,
        SeedSource::FreshR1 => 1,
        SeedSource::DebugR2 => 2,
        SeedSource::Imported => 3,
        SeedSource::NewGame => 4,
        SeedSource::NormalSave => 5,
    }
}

fn seed_source_label(source: SeedSource) -> &'static str {
    match source {
        SeedSource::Blank => "Blank research",
        SeedSource::FreshR1 => "Fresh defaults",
        SeedSource::DebugR2 => "Debug/R2 internal entry",
        SeedSource::Imported => "Imported title payload",
        SeedSource::NewGame => "Ordinary New Game",
        SeedSource::NormalSave => "Ordinary Continue",
    }
}

fn decode_seed_source(value: u8) -> io::Result<SeedSource> {
    match value {
        0 => Ok(SeedSource::Blank),
        1 => Ok(SeedSource::FreshR1),
        2 => Ok(SeedSource::DebugR2),
        3 => Ok(SeedSource::Imported),
        4 => Ok(SeedSource::NewGame),
        5 => Ok(SeedSource::NormalSave),
        _ => Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "viewer profile seed origin is invalid",
        )),
    }
}

fn encode_build(build: GameBuild) -> u8 {
    match build {
        GameBuild::Unknown => 0,
        GameBuild::Usa => 1,
        GameBuild::Japan => 2,
        GameBuild::Debug => 3,
    }
}

fn decode_build(value: u8) -> io::Result<GameBuild> {
    match value {
        0 => Ok(GameBuild::Unknown),
        1 => Ok(GameBuild::Usa),
        2 => Ok(GameBuild::Japan),
        3 => Ok(GameBuild::Debug),
        _ => Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "viewer profile build is invalid",
        )),
    }
}

struct ProfileReader<'a> {
    bytes: &'a [u8],
    at: usize,
}

impl<'a> ProfileReader<'a> {
    fn new(bytes: &'a [u8]) -> Self {
        Self { bytes, at: 0 }
    }

    fn take(&mut self, count: usize) -> io::Result<&'a [u8]> {
        let end = self.at.checked_add(count).ok_or_else(|| {
            io::Error::new(io::ErrorKind::InvalidData, "viewer profile offset overflow")
        })?;
        let value = self.bytes.get(self.at..end).ok_or_else(|| {
            io::Error::new(io::ErrorKind::UnexpectedEof, "viewer profile is truncated")
        })?;
        self.at = end;
        Ok(value)
    }

    fn u8(&mut self) -> io::Result<u8> {
        self.take(1)?.first().copied().ok_or_else(|| {
            io::Error::new(io::ErrorKind::UnexpectedEof, "viewer profile is truncated")
        })
    }

    fn u32(&mut self) -> io::Result<u32> {
        let bytes: [u8; 4] = self.take(4)?.try_into().map_err(io::Error::other)?;
        Ok(u32::from_le_bytes(bytes))
    }

    fn u64(&mut self) -> io::Result<u64> {
        let bytes: [u8; 8] = self.take(8)?.try_into().map_err(io::Error::other)?;
        Ok(u64::from_le_bytes(bytes))
    }

    fn string(&mut self) -> io::Result<String> {
        let count = usize::try_from(self.u32()?).map_err(io::Error::other)?;
        if count > MAX_STRING_BYTES {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "viewer profile string exceeds its byte budget",
            ));
        }
        String::from_utf8(self.take(count)?.to_vec()).map_err(|error| {
            io::Error::new(
                io::ErrorKind::InvalidData,
                format!("viewer profile string is not UTF-8: {error}"),
            )
        })
    }

    fn optional_string(&mut self) -> io::Result<Option<String>> {
        if self.u8()? == 0 {
            Ok(None)
        } else {
            self.string().map(Some)
        }
    }

    fn optional_u32(&mut self) -> io::Result<Option<u32>> {
        if self.u8()? == 0 {
            Ok(None)
        } else {
            self.u32().map(Some)
        }
    }

    fn finished(&self) -> bool {
        self.at == self.bytes.len()
    }
}

fn short(value: &str) -> &str {
    value.get(..12).unwrap_or(value)
}

#[cfg(test)]
#[path = "../tests/unit/session_profile/tests.rs"]
mod tests;
