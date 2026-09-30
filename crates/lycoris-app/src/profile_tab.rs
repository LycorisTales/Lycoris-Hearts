use crate::profile_model::{self, Preset, PresetProfiles, ProfileEntry};
use egui::Ui;
use lycoris_engine::{
    game_state::ReadySessionSeed,
    profile::{
        CharacterProfile, ClockProfile, EVENT_FLAG_COUNT, GameProfile, InventoryRow, PersonalField,
        read_personal_field,
    },
};

/// Flags shown on one page of the grid. The array is 8,192 bits; a page of 256
/// is thirty-two rows of eight and fills the panel without a scroll bar per
/// flag.
pub const FLAGS_PER_PAGE: u32 = 256;
/// Flags per grid row.
const FLAGS_PER_ROW: u32 = 8;
/// Retained status lines. The tab's memory stays bounded like the shell's.
const MAX_STATUS: usize = 32;
/// Characters one search shows. The roster is 305 records; this only bounds a
/// damaged one.
const SEARCH_LIMIT: usize = 320;

/// Which of a record's two item banks the equipment rows edit.
///
/// The game keeps two: a small one for special items and a large one for
/// everything else, and the shipped item table decides which an item belongs
/// to. Both are shown, because a profile states a whole bank.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Bank {
    Special,

    Normal,
}

impl Bank {
    /// The engine-side name, for a debug tooltip and for a report.
    fn evidence(self) -> &'static str {
        match self {
            Self::Special => "Special-item inventory, up to 10 entries",
            Self::Normal => "Normal-item inventory, up to 100 entries",
        }
    }

    /// What the page prints.
    fn display(self) -> &'static str {
        match self {
            Self::Special => "Special items",
            Self::Normal => "Normal items",
        }
    }

    fn capacity(self) -> usize {
        match self {
            Self::Special => lycoris_engine::inventory::SPECIAL_BANK_CAPACITY,
            Self::Normal => lycoris_engine::inventory::NORMAL_BANK_CAPACITY,
        }
    }

    fn rows(self, entry: &CharacterProfile) -> Option<&Vec<InventoryRow>> {
        match self {
            Self::Special => entry.special_bank.as_ref(),
            Self::Normal => entry.normal_bank.as_ref(),
        }
    }

    fn rows_mut(self, entry: &mut CharacterProfile) -> &mut Option<Vec<InventoryRow>> {
        match self {
            Self::Special => &mut entry.special_bank,
            Self::Normal => &mut entry.normal_bank,
        }
    }
}

/// Which section of the document the central area shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Section {
    Party,
    Characters,
    Flags,
    Clock,
    Values,
}

impl Section {
    pub const ALL: [Self; 5] = [
        Self::Party,
        Self::Characters,
        Self::Flags,
        Self::Clock,
        Self::Values,
    ];

    /// The tab strip's own words. Game terms only.
    pub fn label(self) -> &'static str {
        match self {
            Self::Party => "Party",
            Self::Characters => "Characters",
            Self::Flags => "Event flags",
            Self::Clock => "World clock",
            Self::Values => "Global values",
        }
    }

    /// One plain sentence under the heading.
    pub fn explanation(self) -> &'static str {
        match self {
            Self::Party => "Who travels together, and who the player controls.",
            Self::Characters => {
                "Everyone in the game: their level, health, battle stats and what they carry."
            }
            Self::Flags => {
                "The game's memory of what has already happened. There are 8,192 of them, \
                 numbered 0 to 8191."
            }
            Self::Clock => "The time of day the world is at.",
            Self::Values => {
                "Numbers events leave behind for other events to read. There are 256, numbered 0 \
                 to 255."
            }
        }
    }
}

/// Which profile the page is looking at.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Viewing {
    /// One of the read-only profiles the game itself defines.
    Preset(Preset),
    /// The user's own document, saved under this name or not saved yet.
    Own,
}

/// The Profile workspace's own state. It owns the edited document and nothing
/// else: no GPU resource, no session and no engine state.
pub struct ProfileTab {
    /// `<config dir>/game-profiles/*.profile`, refreshed by [`Self::refresh`].
    pub entries: Vec<ProfileEntry>,
    /// The read-only profiles, pulled once per attached source.
    pub presets: PresetProfiles,
    /// Which profile the page is showing.
    pub viewing: Viewing,
    /// The document being edited.
    pub profile: GameProfile,
    /// The name the document was loaded from or last saved as.
    pub name: String,
    /// True once an edit has been made since the last load or save.
    pub dirty: bool,
    /// Bind the edited document to the next Play.
    pub apply_to_next_play: bool,
    pub section: Section,
    /// The character the stat and item editors act on, `0..=304`.
    pub character: u32,
    /// What the character search box holds.
    pub character_search: String,
    /// Show the save state whose meaning this project has not recovered.
    pub show_unnamed: bool,
    /// First flag of the shown page, a multiple of [`FLAGS_PER_PAGE`].
    pub flag_page: u32,
    /// Flag number to jump to, as typed.
    pub flag_search: String,
    /// The inclusive run the range controls act on.
    pub range_first: u32,
    pub range_last: u32,
    /// The global value row being added.
    pub value_id: u32,
    pub value_value: u32,
    /// The item row being added.
    pub new_item: u16,
    pub new_quantity: u8,
    pub new_equipped: bool,
    /// What the last action did, newest last, bounded.
    pub status: Vec<String>,
    /// What the last action refused, newest last, bounded.
    pub errors: Vec<String>,
    /// Set when the directory could not be listed at all.
    listed: bool,
    /// What the right-hand column is reading: the game as it is playing right
    /// now, or the state a cutscene starts from.
    ///
    /// Set once per frame by the shell from
    /// [`crate::cutscene_view::CutsceneState::live_state`]. `None` means no
    /// session is running and the page is showing the seed.
    pub live: Option<LiveView>,
}

/// The running session the page is reading, in the page's own words.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LiveView {
    /// `FILE/SCRIPT` of the event being played.
    pub event: String,
    /// The executed tick the shown state was sampled at.
    pub tick: u64,
    /// Whether the transport is running rather than paused or stopped.
    pub playing: bool,
}

impl LiveView {
    /// The one line the page prints above every section while a session is
    /// running, so a reader is never in doubt about which state is on screen.
    #[must_use]
    pub fn banner(&self) -> String {
        format!(
            "Showing the game as it is now — event {}, {} at moment {}. These values change while the event plays.",
            self.event,
            if self.playing { "playing" } else { "paused" },
            self.tick,
        )
    }
}

impl Default for ProfileTab {
    fn default() -> Self {
        Self {
            entries: Vec::new(),
            presets: PresetProfiles::default(),
            viewing: Viewing::Preset(Preset::GameStart),
            profile: GameProfile::default(),
            name: String::new(),
            dirty: false,
            apply_to_next_play: false,
            section: Section::Party,
            character: 1,
            character_search: String::new(),
            show_unnamed: false,
            flag_page: 0,
            flag_search: String::new(),
            range_first: 0,
            range_last: 0,
            value_id: 17,
            value_value: 0,
            new_item: 1,
            new_quantity: 1,
            new_equipped: false,
            status: Vec::new(),
            errors: Vec::new(),
            listed: false,
            live: None,
        }
    }
}

impl ProfileTab {
    /// What the comparison column is headed.
    ///
    /// The page has always shown one reference column beside the document's
    /// own values. While an event is playing, that reference is the **running**
    /// state the scripts are mutating; with nothing playing it is the state a
    /// cutscene starts from. The heading is the whole of how a reader tells
    /// them apart, so it is one function and every column uses it.
    #[must_use]
    pub fn comparison_heading(&self) -> &'static str {
        match self.live {
            Some(_) => "Now playing",
            None => "Game start",
        }
    }

    fn note(&mut self, line: String) {
        if self.status.len() >= MAX_STATUS {
            self.status.remove(0);
        }
        self.status.push(line);
    }

    fn fail(&mut self, line: String) {
        if self.errors.len() >= MAX_STATUS {
            self.errors.remove(0);
        }
        self.errors.push(line);
    }

    /// Re-read the profile directory.
    pub fn refresh(&mut self) {
        self.entries = profile_model::list();
        self.listed = true;
    }

    fn ensure_listed(&mut self) {
        if !self.listed {
            self.refresh();
        }
    }

    /// Pull the read-only profiles once, when the attached source changes.
    ///
    /// They are held behind the attach worker's lock and a Game start document
    /// is 305 characters and 994 item rows, so this copies them exactly once
    /// per source rather than once per frame.
    pub fn sync_presets(&mut self, presets: &PresetProfiles) {
        let same_source = self.presets.identity == presets.identity;
        let already_ready = self.presets.is_ready();
        if same_source && (already_ready || !presets.is_ready()) {
            return;
        }
        self.presets = presets.clone();
        if self.presets.is_ready() {
            self.note(format!("game start: {}", self.presets.status));
        }
    }

    /// The document the page is showing: the user's own, or the read-only one
    /// it has selected.
    #[must_use]
    pub fn shown(&self) -> &GameProfile {
        match self.viewing {
            Viewing::Own => &self.profile,
            Viewing::Preset(preset) => self.presets.get(preset).unwrap_or(&self.profile),
        }
    }

    /// True while the page is showing something the user may not change.
    #[must_use]
    pub fn read_only(&self) -> bool {
        matches!(self.viewing, Viewing::Preset(_))
    }

    /// The state a new game begins with, when it is known.
    #[must_use]
    pub fn game_start(&self) -> Option<&GameProfile> {
        self.presets.game_start.as_ref()
    }

    /// The document bound to the next Play, when the binding is on and the
    /// document states anything. An empty profile binds nothing: applying it
    /// would be a no-op and claiming a seeded run would be a lie. A read-only
    /// profile is never bound either — it *is* what Play already starts from.
    #[must_use]
    pub fn binding(&self) -> Option<(String, GameProfile)> {
        if !self.apply_to_next_play || self.read_only() || self.profile.is_empty() {
            return None;
        }
        let name = if self.name.is_empty() {
            "unsaved profile".to_owned()
        } else {
            self.name.clone()
        };
        Some((name, self.profile.clone()))
    }

    pub fn load(&mut self, name: &str) {
        match profile_model::load_named(name) {
            Ok(profile) => {
                self.profile = profile;
                self.name = name.to_owned();
                self.viewing = Viewing::Own;
                self.dirty = false;
                let summary = describe(&self.profile);
                self.note(format!("opened “{name}” — {summary}"));
            }
            Err(error) => self.fail(error),
        }
    }

    pub fn save(&mut self) {
        if self.read_only() {
            self.fail(
                "this profile belongs to the game and cannot be changed; use “New profile” to \
                 start your own copy of it"
                    .to_owned(),
            );
            return;
        }
        let name = self.name.trim().to_owned();
        if let Err(error) = profile_model::validate_name(&name) {
            self.fail(error);
            return;
        }
        if let Err(error) = self.profile.validate() {
            self.fail(format!("“{name}” was not saved: {error}"));
            return;
        }
        match profile_model::save_named(&name, &self.profile) {
            Ok(path) => {
                self.dirty = false;
                self.note(format!("saved “{name}” to {}", path.display()));
                self.refresh();
            }
            Err(error) => self.fail(error),
        }
    }

    /// Start a new document from the state a new game begins with, so an edit
    /// is a change to something real rather than to nothing at all.
    pub fn new_from_game_start(&mut self) {
        match self.game_start().cloned() {
            Some(mut start) => {
                start.note = "started from the game start".to_owned();
                self.profile = start;
                self.note(
                    "new profile, copied from Game start (fresh) — every value is the one a new \
                     game begins with until you change it"
                        .to_owned(),
                );
            }
            None => {
                self.profile = GameProfile::default();
                self.note(
                    "new empty profile; it changes nothing until you edit it. Attach a game \
                     source to start from the game's own values instead."
                        .to_owned(),
                );
            }
        }
        self.name.clear();
        self.viewing = Viewing::Own;
        self.dirty = true;
    }

    /// Put one character back to the state the game starts it in.
    pub fn reset_character(&mut self) {
        let character = self.character;
        let start = self.game_start().cloned();
        let label = self.presets.character_label(character);
        if profile_model::reset_character_to_game_start(
            &mut self.profile,
            character,
            start.as_ref(),
        ) {
            self.dirty = true;
            self.note(format!("{label} is back to the game start"));
        } else {
            self.note(format!("{label} was already at the game start"));
        }
    }

    fn entry(&mut self) -> &mut CharacterProfile {
        self.profile.characters.entry(self.character).or_default()
    }

    fn prune_character(&mut self) {
        if self
            .profile
            .characters
            .get(&self.character)
            .is_some_and(CharacterProfile::is_empty)
        {
            self.profile.characters.remove(&self.character);
        }
    }
}

#[must_use]
pub fn describe(profile: &GameProfile) -> String {
    if profile.is_empty() {
        return "changes nothing".to_owned();
    }
    let mut parts: Vec<String> = Vec::new();
    if profile.current_character.is_some() {
        parts.push("who the player controls".to_owned());
    }
    if profile.party.is_some() {
        parts.push("the party".to_owned());
    }
    if profile.clock.is_some() {
        parts.push("the world clock".to_owned());
    }
    if !profile.flags.is_empty() {
        parts.push(format!("{} event flags", profile.flags.len()));
    }
    if !profile.global_values.is_empty() {
        parts.push(format!("{} global values", profile.global_values.len()));
    }
    if !profile.characters.is_empty() {
        let items: usize = profile
            .characters
            .values()
            .map(|entry| {
                entry.special_bank.as_ref().map_or(0, Vec::len)
                    + entry.normal_bank.as_ref().map_or(0, Vec::len)
            })
            .sum();
        parts.push(format!("{} characters", profile.characters.len()));
        if items > 0 {
            parts.push(format!("{items} carried items"));
        }
    }
    format!("sets {}", parts.join(", "))
}

/// The engine provenance of one field, for a tooltip. Empty in a release build.
fn field_provenance(field: &PersonalField) -> String {
    if crate::shell::DEBUG_UI {
        format!(
            "\n{} · allowed range {}..={}",
            field.key, field.min, field.max
        )
    } else {
        String::new()
    }
}

/// One item row's hover: always what kind of thing it is and its number — the
/// pair the page printed before names were recovered — and, in a debug-ui
/// build, where the written name came from.
fn item_hover(tab: &ProfileTab, item: u16) -> String {
    format!(
        "{}{}",
        tab.presets.item_kind_and_number(item),
        debug_note("Item names come from the selected game data.")
    )
}

/// A debug-only provenance clause for a tooltip. Empty in a release build.
fn debug_note(text: &str) -> String {
    if crate::shell::DEBUG_UI {
        format!("\n{text}")
    } else {
        String::new()
    }
}

// ---------------------------------------------------------------------------
// The browser: the profiles themselves
// ---------------------------------------------------------------------------

/// The left-hand list: the game's own read-only profiles first, then every
/// `*.profile` the user has saved, the name to save as, and the binding that
/// seeds the next Play.
///
/// `bound` is what the session profile lifecycle is *actually* holding for the
/// next Play, read back from
/// [`crate::session_profile::SessionProfiles::next_play_profile_name`], and
/// `base` is which profile Play clones before that binding is applied, so the
/// panel reports what playback has rather than what this tab wants.
pub fn browser(
    tab: &mut ProfileTab,
    ui: &mut Ui,
    presets: &PresetProfiles,
    bound: Option<&str>,
    base: &str,
) {
    tab.ensure_listed();
    tab.sync_presets(presets);

    ui.horizontal_wrapped(|ui| {
        if ui.button("Rescan").clicked() {
            tab.refresh();
        }
        if ui
            .button("New profile")
            .on_hover_text(
                "Starts a copy of Game start (fresh), so every value begins where a new game \
                 begins.",
            )
            .clicked()
        {
            tab.new_from_game_start();
        }
    });
    ui.separator();

    // What the page is reading right now, before anything else on it: a
    // running event's own state, or the seed.
    match &tab.live {
        Some(live) => {
            ui.colored_label(egui::Color32::LIGHT_GREEN, "Showing: the game, live");
            ui.small(live.banner());
        }
        None => {
            ui.small("Showing: the state a cutscene starts from. Nothing is playing.");
        }
    }
    ui.separator();

    ui.strong("The game's own");
    ui.small("Read-only. This is what a cutscene is set up with.");
    for preset in Preset::ALL.into_iter().filter(|preset| preset.shown()) {
        let ready = tab.presets.get(preset).is_some();
        let selected = tab.viewing == Viewing::Preset(preset);
        let text = if ready {
            preset.display().to_owned()
        } else {
            format!("{} — not read yet", preset.display())
        };
        let clicked = ui
            .add_enabled_ui(ready, |ui| ui.selectable_label(selected, text))
            .inner
            .on_hover_text(preset.explanation())
            .clicked();
        if clicked && ready {
            tab.viewing = Viewing::Preset(preset);
        }
    }
    if !tab.presets.status.is_empty() {
        ui.small(&tab.presets.status);
    }
    ui.separator();

    ui.strong("Your profiles");
    match profile_model::profile_dir() {
        Some(directory) => {
            ui.small(directory.display().to_string());
        }
        None => {
            ui.colored_label(
                egui::Color32::LIGHT_RED,
                "This computer has nowhere to keep profiles, so anything you edit here lasts only \
                 while the viewer is open.",
            );
        }
    }
    let mut load = None;
    egui::ScrollArea::vertical()
        .auto_shrink([false, false])
        .max_height(220.0)
        .show(ui, |ui| {
            if tab.entries.is_empty() {
                ui.weak("You have not saved a profile yet.");
            }
            for entry in &tab.entries {
                let selected = tab.viewing == Viewing::Own && entry.name == tab.name;
                if ui
                    .selectable_label(selected, &entry.name)
                    .on_hover_text(entry.path.display().to_string())
                    .clicked()
                {
                    load = Some(entry.name.clone());
                }
            }
        });
    if let Some(name) = load {
        tab.load(&name);
    }
    ui.horizontal_wrapped(|ui| {
        ui.label("Name");
        ui.add(
            egui::TextEdit::singleline(&mut tab.name)
                .desired_width(140.0)
                .hint_text("profile name"),
        );
        if ui
            .add_enabled(!tab.read_only(), egui::Button::new("Save"))
            .clicked()
        {
            tab.save();
        }
    });
    ui.small("Letters, digits, spaces, - and _; 1 to 64 characters.");
    ui.separator();

    ui.checkbox(&mut tab.apply_to_next_play, "Apply to the next Play")
        .on_hover_text(
            "The next time you press Play, the game starts from its usual state with your \
             changes applied on top. The event playing right now is not touched.",
        );
    ui.small(format!("The next Play starts from: {base}"));
    match bound {
        Some(name) => {
            ui.small(format!("…with your changes from “{name}” applied on top."));
        }
        None if tab.apply_to_next_play && tab.read_only() => {
            ui.small("…unchanged: you are looking at one of the game's own profiles.");
        }
        None if tab.apply_to_next_play => {
            ui.small("…unchanged: this profile changes nothing yet.");
        }
        None => {
            ui.small("…unchanged.");
        }
    }
}

// ---------------------------------------------------------------------------
// The central editor
// ---------------------------------------------------------------------------

/// The Profile workspace's central area.
///
/// `presets` is the read-only set the browser also pulls, taken here as well
/// because a narrow window drops the browser panel; `base` is the seed the
/// session was actually initialized with, when there is one, and it supplies the
/// record the page shows beside each edited value. Without it the page falls
/// back to the Game start document, which is the same thing for the default
/// base.
pub fn central(
    tab: &mut ProfileTab,
    ui: &mut Ui,
    presets: &PresetProfiles,
    base: Option<&ReadySessionSeed>,
) {
    // A narrow window drops the browser panel entirely, so the central area
    // pulls the read-only documents too rather than showing a page with no
    // game start on it.
    tab.sync_presets(presets);
    let read_only = tab.read_only();
    ui.horizontal_wrapped(|ui| match &tab.viewing {
        Viewing::Preset(preset) => {
            ui.heading(preset.display());
            ui.label("· the game's own, read-only");
        }
        Viewing::Own => {
            ui.heading(if tab.name.is_empty() {
                "Unsaved profile".to_owned()
            } else {
                tab.name.clone()
            });
            if tab.dirty {
                ui.colored_label(egui::Color32::LIGHT_YELLOW, "· not saved yet");
            }
        }
    });
    match &tab.viewing {
        Viewing::Preset(preset) => ui.small(preset.explanation()),
        Viewing::Own => ui.small(describe(&tab.profile)),
    };
    if read_only {
        ui.horizontal_wrapped(|ui| {
            if ui
                .button("Make my own copy of this")
                .on_hover_text("Copies Game start (fresh) into a profile you can edit.")
                .clicked()
            {
                tab.new_from_game_start();
            }
        });
    } else {
        ui.horizontal_wrapped(|ui| {
            ui.label("What this profile is for");
            if ui
                .add(
                    egui::TextEdit::singleline(&mut tab.profile.note)
                        .desired_width(320.0)
                        .hint_text("a note to yourself"),
                )
                .changed()
            {
                tab.dirty = true;
            }
        });
    }
    ui.separator();
    ui.horizontal_wrapped(|ui| {
        for section in Section::ALL {
            ui.selectable_value(&mut tab.section, section, section.label());
        }
    });
    ui.small(tab.section.explanation());
    // Which state the reference column is reading. It is printed on every
    // section, above the values themselves, because the same grid means two
    // different things depending on the answer.
    match &tab.live {
        Some(live) => {
            ui.colored_label(egui::Color32::LIGHT_GREEN, live.banner());
        }
        None => {
            ui.small(
                "Nothing is playing, so the column beside your values is the state a cutscene                  starts from.",
            );
        }
    }
    ui.separator();
    egui::ScrollArea::vertical()
        .auto_shrink([false, false])
        .show(ui, |ui| match tab.section {
            Section::Party => party_section(tab, ui, base),
            Section::Characters => characters_section(tab, ui, base),
            Section::Flags => flags_section(tab, ui, base),
            Section::Clock => clock_section(tab, ui, base),
            Section::Values => values_section(tab, ui, base),
        });
    if !tab.errors.is_empty() || !tab.status.is_empty() {
        ui.separator();
        for line in tab.status.iter().rev().take(3) {
            ui.small(line);
        }
        for line in tab.errors.iter().rev().take(3) {
            ui.colored_label(egui::Color32::LIGHT_RED, line);
        }
    }
}

/// How a character is written on the page.
///
/// The shipped roster is the first source, because it is available as soon as a
/// source is attached and before anything has been played. When it has not been
/// read the session's own records carry the same name at the same place, so the
/// page falls back to those; only a character neither can name is written as
/// "Character N".
fn person(tab: &ProfileTab, base: Option<&ReadySessionSeed>, character: u32) -> String {
    if tab.presets.character_name(character).is_some() || base.is_none() {
        return tab.presets.character_label(character);
    }
    profile_model::character_label(base.map(|seed| &seed.state), character)
}

/// The same, for a party slot, where zero is nobody.
fn party_member(tab: &ProfileTab, base: Option<&ReadySessionSeed>, character: u16) -> String {
    if character == 0 {
        return "Nobody".to_owned();
    }
    if tab.presets.character_name(u32::from(character)).is_some() || base.is_none() {
        return tab.presets.party_slot_label(character);
    }
    profile_model::party_slot_label(base.map(|seed| &seed.state), character)
}

/// The record the page compares against, for one character: the session's own
/// base when a session has been initialized, otherwise the Game start document.
fn base_field(
    tab: &ProfileTab,
    base: Option<&ReadySessionSeed>,
    character: u32,
    field: &PersonalField,
) -> Option<i64> {
    if let Some(record) = base.and_then(|seed| seed.state.people.get(character)) {
        return Some(read_personal_field(record, field));
    }
    // Falling back to the document: `GameProfile::capture` states only what is
    // non-zero and never a field the game alone writes, so an absent entry on a
    // writable field is a zero and an absent entry on a read-only one is simply
    // not knowable from a document.
    let start = tab.game_start()?;
    if field.read_only {
        return None;
    }
    Some(
        start
            .characters
            .get(&character)
            .and_then(|entry| entry.fields.get(field.key))
            .copied()
            .unwrap_or(0),
    )
}

/// The party the page compares against.
fn base_party(tab: &ProfileTab, base: Option<&ReadySessionSeed>) -> Option<[u16; 5]> {
    if let Some(seed) = base {
        return Some(seed.state.config.party());
    }
    tab.game_start()?.party
}

fn base_current_character(tab: &ProfileTab, base: Option<&ReadySessionSeed>) -> Option<u16> {
    if let Some(seed) = base {
        return Some(seed.state.config.current_character());
    }
    tab.game_start()?.current_character
}

// ---------------------------------------------------------------------------
// Party
// ---------------------------------------------------------------------------

fn party_section(tab: &mut ProfileTab, ui: &mut Ui, base: Option<&ReadySessionSeed>) {
    let read_only = tab.read_only();
    let last = lycoris_engine::personal::PERSONAL_COUNT as u16 - 1;
    let shown_party = tab.shown().party;
    let shown_current = tab.shown().current_character;
    let start_party = base_party(tab, base);
    let start_current = base_current_character(tab, base);

    ui.strong("Who the player controls");
    ui.small(
        "The character the game treats as the one being played. Cutscenes ask for it by name.",
    );
    match (read_only, shown_current) {
        (true, Some(character)) => {
            ui.label(person(tab, base, u32::from(character)));
        }
        (true, None) => {
            ui.weak("Left to the game.");
        }
        (false, _) => {
            let mut stated = shown_current.is_some();
            if ui
                .checkbox(&mut stated, "Choose who the player controls")
                .on_hover_text(debug_note(
                    "The character currently controlled by the player.",
                ))
                .changed()
            {
                tab.profile.current_character = stated.then(|| start_current.unwrap_or(1));
                tab.dirty = true;
            }
            if let Some(character) = tab.profile.current_character {
                let mut chosen = character;
                if character_chooser(&tab.presets, ui, "controls", &mut chosen, last) {
                    tab.profile.current_character = Some(chosen);
                    tab.dirty = true;
                }
            } else {
                ui.weak("Left to the game.");
            }
        }
    }
    if let Some(character) = start_current {
        ui.small(format!(
            "{}: {}",
            tab.comparison_heading(),
            person(tab, base, u32::from(character))
        ));
    }
    ui.separator();

    ui.strong("Who is in the party");
    ui.small("Five slots. An empty slot is nobody.");
    match (read_only, shown_party) {
        (true, Some(party)) => {
            for (slot, member) in party.iter().enumerate() {
                ui.label(format!(
                    "Slot {} — {}",
                    slot + 1,
                    party_member(tab, base, *member)
                ));
            }
        }
        (true, None) => {
            ui.weak("Left to the game.");
        }
        (false, _) => {
            let mut stated = shown_party.is_some();
            if ui
                .checkbox(&mut stated, "Choose the whole party")
                .on_hover_text(
                    "A profile states the party as all five slots at once, the way the game \
                     stores it.",
                )
                .changed()
            {
                tab.profile.party = stated.then(|| start_party.unwrap_or([1, 0, 0, 0, 0]));
                tab.dirty = true;
            }
            if let Some(mut party) = tab.profile.party {
                let mut changed = false;
                for (slot, member) in party.iter_mut().enumerate() {
                    ui.horizontal_wrapped(|ui| {
                        ui.label(format!("Slot {}", slot + 1));
                        changed |= character_chooser(
                            &tab.presets,
                            ui,
                            &format!("party{slot}"),
                            member,
                            last,
                        );
                    });
                }
                if changed {
                    tab.profile.party = Some(party);
                    tab.dirty = true;
                }
            } else {
                ui.weak("Left to the game.");
            }
        }
    }
    if let Some(party) = start_party {
        let names: Vec<String> = party
            .iter()
            .map(|member| party_member(tab, base, *member))
            .collect();
        ui.small(format!(
            "{}: {}",
            tab.comparison_heading(),
            names.join(", ")
        ));
    }
}

/// One character picker: a number spinner with the name printed beside it, so
/// the number never stands alone.
fn character_chooser(
    presets: &PresetProfiles,
    ui: &mut Ui,
    id: &str,
    character: &mut u16,
    last: u16,
) -> bool {
    let mut changed = false;
    ui.push_id(id, |ui| {
        changed = ui
            .add(egui::DragValue::new(character).range(0..=last))
            .changed();
        ui.label(presets.party_slot_label(*character));
    });
    changed
}

// ---------------------------------------------------------------------------
// Characters
// ---------------------------------------------------------------------------

fn characters_section(tab: &mut ProfileTab, ui: &mut Ui, base: Option<&ReadySessionSeed>) {
    ui.horizontal_wrapped(|ui| {
        ui.label("Find a character");
        ui.add(
            egui::TextEdit::singleline(&mut tab.character_search)
                .desired_width(160.0)
                .hint_text("name or number"),
        );
        if ui.small_button("Clear").clicked() {
            tab.character_search.clear();
        }
    });
    let matches = if tab.presets.roster.is_empty() {
        (0..lycoris_engine::personal::PERSONAL_COUNT as u32).collect()
    } else {
        tab.presets.search(&tab.character_search, SEARCH_LIMIT)
    };
    if matches.is_empty() {
        ui.weak("No character has that name or number.");
    }
    let mut chosen = tab.character;
    egui::ScrollArea::vertical()
        .id_salt("profile_character_list")
        .auto_shrink([false, false])
        .max_height(140.0)
        .show(ui, |ui| {
            ui.horizontal_wrapped(|ui| {
                for character in &matches {
                    let selected = *character == tab.character;
                    let edited = tab.profile.characters.contains_key(character);
                    let mut text = person(tab, base, *character);
                    if edited {
                        text.push_str(" •");
                    }
                    if ui
                        .selectable_label(selected, text)
                        .on_hover_text(if edited {
                            "This profile changes something about this character."
                        } else {
                            "This profile leaves this character to the game."
                        })
                        .clicked()
                    {
                        chosen = *character;
                    }
                }
            });
        });
    if chosen != tab.character {
        tab.character = chosen;
    }
    ui.separator();

    let character = tab.character;
    let read_only = tab.read_only();
    ui.horizontal_wrapped(|ui| {
        ui.strong(person(tab, base, character));
        if !read_only
            && ui
                .button("Reset to game start")
                .on_hover_text(
                    "Puts every one of this character's values back to the state a new game \
                     begins with.",
                )
                .clicked()
        {
            tab.reset_character();
        }
    });
    stats_grid(tab, ui, base);
    ui.separator();
    items_section(tab, ui, base);
}

fn stats_grid(tab: &mut ProfileTab, ui: &mut Ui, base: Option<&ReadySessionSeed>) {
    let read_only = tab.read_only();
    let heading = tab.comparison_heading();
    let character = tab.character;
    let shown = tab.shown().clone();
    let groups = profile_model::stat_rows_grouped(&shown, character);
    let mut edits: Vec<(&'static str, Option<i64>)> = Vec::new();
    ui.checkbox(&mut tab.show_unnamed, "Show values the game has not named")
        .on_hover_text(
            "This viewer knows where these are kept and what the game allows in them, but not what \
         they mean, so they are numbered rather than named.",
        );
    for (group, rows) in &groups {
        if group == &lycoris_engine::profile::FieldGroup::Unnamed && !tab.show_unnamed {
            continue;
        }
        ui.strong(group.display());
        egui::Grid::new(format!("profile_stats_{group:?}"))
            .num_columns(4)
            .striped(true)
            .show(ui, |ui| {
                ui.strong("Change");
                ui.strong("Value");
                ui.strong("This profile");
                ui.strong(heading);
                ui.end_row();
                for row in rows {
                    let field = row.field;
                    let start = base_field(tab, base, character, field);
                    let editable = !read_only && !field.read_only;
                    let mut stated = row.value.is_some();
                    if ui
                        .add_enabled(editable, egui::Checkbox::new(&mut stated, ""))
                        .on_hover_text(if field.read_only {
                            "The game sets this itself; it cannot be changed here."
                        } else {
                            "Tick to set this value; untick to leave it to the game."
                        })
                        .changed()
                    {
                        edits.push((
                            field.key,
                            stated.then(|| row.value.or(start).unwrap_or(field.min.max(0))),
                        ));
                    }
                    ui.label(field.display).on_hover_text(format!(
                        "{}{}",
                        if field.read_only {
                            "Set by the game."
                        } else {
                            "Allowed range is the game's own."
                        },
                        field_provenance(field)
                    ));
                    match row.value {
                        Some(value) => {
                            let mut edited = value;
                            if ui
                                .add_enabled(
                                    editable,
                                    egui::DragValue::new(&mut edited).range(field.min..=field.max),
                                )
                                .changed()
                            {
                                edits.push((field.key, Some(edited)));
                            }
                        }
                        None if field.read_only => {
                            ui.weak("set by the game");
                        }
                        None => {
                            ui.weak("left to the game");
                        }
                    }
                    match start {
                        Some(value) => {
                            ui.monospace(value.to_string());
                        }
                        None => {
                            ui.weak("—");
                        }
                    }
                    ui.end_row();
                }
            });
    }
    for (key, value) in edits {
        match profile_model::set_stat(&mut tab.profile, character, key, value) {
            Ok(()) => tab.dirty = true,
            Err(error) => tab.fail(error),
        }
    }
}

fn items_section(tab: &mut ProfileTab, ui: &mut Ui, base: Option<&ReadySessionSeed>) {
    ui.strong("What this character carries");
    ui.small(
        "Each row is the item's own name, the number carried, and whether it is worn. An item \
         the game does not name shows what kind of thing it is and its number instead.",
    );
    for bank in [Bank::Normal, Bank::Special] {
        item_bank(tab, ui, bank, base);
    }
}

fn item_bank(tab: &mut ProfileTab, ui: &mut Ui, bank: Bank, base: Option<&ReadySessionSeed>) {
    let read_only = tab.read_only();
    let character = tab.character;
    let capacity = bank.capacity();
    let shown = tab.shown().clone();
    let stated_rows = shown
        .characters
        .get(&character)
        .and_then(|entry| bank.rows(entry));

    ui.horizontal_wrapped(|ui| {
        ui.strong(format!("{} (up to {capacity})", bank.display()))
            .on_hover_text(format!(
                "The game keeps two bags: a small one for special items and a large one for \
                 everything else.{}",
                debug_note(bank.evidence())
            ));
        if !read_only {
            let mut stated = stated_rows.is_some();
            if ui
                .checkbox(&mut stated, "Set this list")
                .on_hover_text(
                    "Ticked, this profile decides the whole list. Unticked, the game's own list \
                     is used.",
                )
                .changed()
            {
                if stated {
                    let start = tab
                        .game_start()
                        .and_then(|start| start.characters.get(&character))
                        .and_then(|entry| bank.rows(entry))
                        .cloned()
                        .unwrap_or_default();
                    *bank.rows_mut(tab.entry()) = Some(start);
                } else {
                    *bank.rows_mut(tab.entry()) = None;
                    tab.prune_character();
                }
                tab.dirty = true;
            }
        }
    });

    // The list the page prints: what the profile states, or the base's own.
    let effective: Vec<InventoryRow> = match stated_rows {
        Some(rows) => rows.clone(),
        None => base
            .and_then(|seed| seed.state.people.get(character))
            .map(|record| {
                let entries = match bank {
                    Bank::Special => &record.inventory.first[..],
                    Bank::Normal => &record.inventory.second[..],
                };
                entries
                    .iter()
                    .take_while(|entry| entry.item() != 0)
                    .map(|entry| InventoryRow {
                        item: entry.item(),
                        quantity: entry.quantity(),
                        flags: entry.flags(),
                    })
                    .collect()
            })
            .unwrap_or_default(),
    };
    let editable = !read_only && stated_rows.is_some();
    if !editable {
        if effective.is_empty() {
            ui.weak("Nothing.");
        } else {
            for row in &effective {
                ui.label(format!(
                    "{} ×{}{}",
                    tab.presets.item_label(row.item),
                    row.quantity,
                    if row.flags & 1 != 0 { " — worn" } else { "" }
                ))
                .on_hover_text(item_hover(tab, row.item));
            }
        }
        if stated_rows.is_none() && !read_only {
            ui.small("Left to the game.");
        }
        return;
    }

    let mut remove = None;
    let mut changed = false;
    if let Some(entry) = tab.profile.characters.get_mut(&character)
        && let Some(rows) = bank.rows_mut(entry).as_mut()
    {
        egui::Grid::new(format!("profile_items_{bank:?}"))
            .num_columns(4)
            .striped(true)
            .show(ui, |ui| {
                ui.strong("Item");
                ui.strong("How many");
                ui.strong("Worn");
                ui.strong("");
                ui.end_row();
                for (index, row) in rows.iter_mut().enumerate() {
                    ui.horizontal(|ui| {
                        changed |= ui
                            .add(egui::DragValue::new(&mut row.item).range(0..=u16::MAX))
                            .changed();
                        ui.label(tab.presets.item_label(row.item));
                    });
                    changed |= ui
                        .add(egui::DragValue::new(&mut row.quantity).range(0..=99))
                        .changed();
                    let mut worn = row.flags & 1 != 0;
                    if ui
                        .checkbox(&mut worn, "")
                        .on_hover_text("Whether the character has this equipped.")
                        .changed()
                    {
                        row.flags = (row.flags & !1) | u8::from(worn);
                        changed = true;
                    }
                    if ui.small_button("Remove").clicked() {
                        remove = Some(index);
                    }
                    ui.end_row();
                }
            });
        ui.small(format!("{} of {capacity} carried", rows.len()));
    }
    if let Some(index) = remove
        && let Some(entry) = tab.profile.characters.get_mut(&character)
        && let Some(rows) = bank.rows_mut(entry).as_mut()
        && index < rows.len()
    {
        rows.remove(index);
        changed = true;
    }
    ui.horizontal_wrapped(|ui| {
        ui.label("Add");
        ui.push_id(bank.display(), |ui| {
            ui.add(egui::DragValue::new(&mut tab.new_item).range(1..=u16::MAX));
            ui.label(tab.presets.item_label(tab.new_item));
            ui.add(
                egui::DragValue::new(&mut tab.new_quantity)
                    .range(1..=99)
                    .prefix("×"),
            );
            ui.checkbox(&mut tab.new_equipped, "worn");
        });
        if ui.button("Add").clicked() {
            let row = InventoryRow {
                item: tab.new_item,
                quantity: tab.new_quantity,
                flags: u8::from(tab.new_equipped),
            };
            let full = tab
                .profile
                .characters
                .get(&character)
                .and_then(|entry| bank.rows(entry))
                .is_some_and(|rows| rows.len() >= capacity);
            if full {
                tab.fail(format!(
                    "{} is full: the game holds at most {capacity} of them",
                    bank.display()
                ));
            } else {
                if let Some(rows) = bank.rows_mut(tab.entry()).as_mut() {
                    rows.push(row);
                }
                changed = true;
            }
        }
    });
    if changed {
        tab.dirty = true;
    }
}

// ---------------------------------------------------------------------------
// Event flags
// ---------------------------------------------------------------------------

fn flags_section(tab: &mut ProfileTab, ui: &mut Ui, base: Option<&ReadySessionSeed>) {
    let heading = tab.comparison_heading();
    let read_only = tab.read_only();
    let stated = tab.shown().flags.len();
    ui.label(format!("This profile sets {stated} of them."));
    ui.horizontal_wrapped(|ui| {
        if ui.button("◀ Earlier").clicked() {
            tab.flag_page = tab.flag_page.saturating_sub(FLAGS_PER_PAGE);
        }
        ui.label(format!(
            "Flags {}–{}",
            tab.flag_page,
            (tab.flag_page + FLAGS_PER_PAGE - 1).min(EVENT_FLAG_COUNT - 1)
        ));
        if ui.button("Later ▶").clicked() {
            tab.flag_page = (tab.flag_page + FLAGS_PER_PAGE).min(last_page());
        }
        ui.separator();
        ui.label("Find flag number");
        ui.add(
            egui::TextEdit::singleline(&mut tab.flag_search)
                .desired_width(80.0)
                .hint_text("0 to 8191"),
        );
        if ui.button("Go").clicked() {
            match parse_flag(&tab.flag_search) {
                Ok(index) => {
                    tab.flag_page = page_of(index);
                    tab.range_first = index;
                    tab.range_last = index;
                    tab.note(format!("showing {}", profile_model::flag_label(index)));
                }
                Err(error) => tab.fail(error),
            }
        }
    });
    let highlight = parse_flag(&tab.flag_search).ok();
    if let Some(index) = highlight
        && let Some(description) = profile_model::flag_description(index)
    {
        ui.small(format!("Flag {index} — {description}"));
    }
    if !read_only {
        ui.horizontal_wrapped(|ui| {
            ui.label("Flags");
            ui.add(
                egui::DragValue::new(&mut tab.range_first)
                    .range(0..=(EVENT_FLAG_COUNT - 1))
                    .prefix("from "),
            );
            ui.add(
                egui::DragValue::new(&mut tab.range_last)
                    .range(0..=(EVENT_FLAG_COUNT - 1))
                    .prefix("to "),
            );
            for (label, value) in [
                ("Set", Some(true)),
                ("Clear", Some(false)),
                ("Leave to the game", None),
            ] {
                if ui.button(label).clicked() {
                    let (first, last) = (tab.range_first, tab.range_last);
                    match profile_model::set_flag_range(&mut tab.profile, first, last, value) {
                        Ok(count) => {
                            tab.dirty = true;
                            tab.note(format!("{label}: flags {first} to {last} ({count})"));
                        }
                        Err(error) => tab.fail(error),
                    }
                }
            }
        });
        ui.small(
            "A flag can be set, clear, or left to the game — in which case whatever the game \
             starts with applies.",
        );
    }
    ui.separator();
    let cleared = lycoris_engine::flags::EventFlags::from_words([0; 256]);
    let base_flags = base.map_or(&cleared, |seed| &seed.state.flags);
    let shown = tab.shown().clone();
    let rows = profile_model::flag_page(&shown, base_flags, tab.flag_page, FLAGS_PER_PAGE);
    let mut edits: Vec<(u32, Option<bool>)> = Vec::new();
    egui::Grid::new("profile_flags")
        .num_columns(FLAGS_PER_ROW as usize + 1)
        .striped(true)
        .show(ui, |ui| {
            for (offset, row) in rows.iter().enumerate() {
                if (offset as u32).is_multiple_of(FLAGS_PER_ROW) {
                    ui.monospace(format!("{:>5}", row.index));
                }
                let mut effective = row.effective();
                let response = ui.add_enabled(
                    !read_only,
                    egui::Checkbox::new(&mut effective, format!("{}", row.index)),
                );
                let response = if Some(row.index) == highlight {
                    response.highlight()
                } else {
                    response
                };
                response.on_hover_text(format!(
                    "{}\n{heading}: {}\nThis profile: {}",
                    profile_model::flag_label(row.index),
                    if row.base { "set" } else { "clear" },
                    match row.stated {
                        Some(true) => "set",
                        Some(false) => "clear",
                        None => "leaves it to the game",
                    }
                ));
                if effective != row.effective() {
                    edits.push((row.index, Some(effective)));
                }
                if offset as u32 % FLAGS_PER_ROW == FLAGS_PER_ROW - 1 {
                    ui.end_row();
                }
            }
        });
    let described: Vec<u32> = rows
        .iter()
        .map(|row| row.index)
        .filter(|index| profile_model::flag_description(*index).is_some())
        .collect();
    if !described.is_empty() {
        ui.separator();
        ui.small("Flags on this page this viewer can describe:");
        for index in described {
            ui.small(profile_model::flag_label(index));
        }
    }
    for (index, value) in edits {
        match profile_model::set_flag(&mut tab.profile, index, value) {
            Ok(()) => tab.dirty = true,
            Err(error) => tab.fail(error),
        }
    }
}

// ---------------------------------------------------------------------------
// Global values
// ---------------------------------------------------------------------------

fn values_section(tab: &mut ProfileTab, ui: &mut Ui, base: Option<&ReadySessionSeed>) {
    let heading = tab.comparison_heading();
    let read_only = tab.read_only();
    if !read_only {
        ui.horizontal_wrapped(|ui| {
            ui.add(
                egui::DragValue::new(&mut tab.value_id)
                    .range(0..=(lycoris_engine::game_state::GLOBAL_EVENT_VALUES as u32 - 1)),
            );
            ui.label(profile_model::global_value_label(tab.value_id));
            ui.add(egui::DragValue::new(&mut tab.value_value).prefix("= "));
            if ui.button("Set").clicked() {
                tab.profile
                    .global_values
                    .insert(tab.value_id, tab.value_value);
                tab.dirty = true;
            }
        });
        ui.separator();
    }
    let shown = tab.shown().clone();
    let mut remove = None;
    let mut changed = false;
    egui::Grid::new("profile_values")
        .num_columns(4)
        .striped(true)
        .show(ui, |ui| {
            ui.strong("Value");
            ui.strong("This profile");
            ui.strong(heading);
            ui.strong("");
            ui.end_row();
            for (id, value) in &shown.global_values {
                ui.label(profile_model::global_value_label(*id));
                if read_only {
                    ui.monospace(value.to_string());
                } else if let Some(slot) = tab.profile.global_values.get_mut(id) {
                    changed |= ui.add(egui::DragValue::new(slot)).changed();
                } else {
                    ui.monospace(value.to_string());
                }
                match base.and_then(|seed| seed.state.global_values.get(*id as usize)) {
                    Some(start) => {
                        ui.monospace(start.to_string());
                    }
                    None => {
                        ui.weak("—");
                    }
                }
                if !read_only && ui.small_button("Leave to the game").clicked() {
                    remove = Some(*id);
                }
                ui.end_row();
            }
        });
    if shown.global_values.is_empty() {
        ui.weak("This profile leaves every global value to the game.");
    }
    if let Some(id) = remove {
        tab.profile.global_values.remove(&id);
        changed = true;
    }
    if changed {
        tab.dirty = true;
    }
}

// ---------------------------------------------------------------------------
// World clock
// ---------------------------------------------------------------------------

fn clock_section(tab: &mut ProfileTab, ui: &mut Ui, base: Option<&ReadySessionSeed>) {
    let read_only = tab.read_only();
    if let Some(seed) = base {
        let clock = seed.state.config.world_clock();
        ui.small(format!(
            "{}: {}",
            tab.comparison_heading(),
            profile_model::world_clock_label(clock.counters[0])
        ));
    }
    let shown = tab.shown().clock;
    if read_only {
        match shown {
            Some(clock) => {
                ui.label(profile_model::world_clock_label(clock.counters[0]));
                ui.small(if clock.enabled {
                    "The clock is running."
                } else {
                    "The clock is stopped."
                });
            }
            None => {
                ui.weak("Left to the game.");
            }
        }
        return;
    }
    let mut stated = shown.is_some();
    if ui
        .checkbox(&mut stated, "Set the time of day")
        .on_hover_text(debug_note("The active world clock and its running state."))
        .changed()
    {
        tab.profile.clock = stated.then_some(ClockProfile {
            counters: [crate::playback::DEFAULT_WORLD_CLOCK_TICKS, 0],
            selected: 0,
            running: [true, false],
            enabled: true,
        });
        tab.dirty = true;
    }
    let Some(clock) = tab.profile.clock.as_mut() else {
        ui.weak("Left to the game.");
        return;
    };
    let mut changed = false;
    for (index, counter) in clock.counters.iter_mut().enumerate() {
        let parts = lycoris_engine::world::clock::TimeParts::split(*counter);
        let mut day = parts.day;
        let mut hour = parts.hour;
        let mut minute = parts.minute;
        ui.horizontal_wrapped(|ui| {
            ui.label(if index == 0 {
                "Main clock"
            } else {
                "Second clock"
            });
            let mut edited = false;
            edited |= ui
                .add(egui::DragValue::new(&mut day).range(0..=364).prefix("Day "))
                .changed();
            edited |= ui
                .add(egui::DragValue::new(&mut hour).range(0..=23).suffix(" h"))
                .changed();
            edited |= ui
                .add(
                    egui::DragValue::new(&mut minute)
                        .range(0..=59)
                        .suffix(" min"),
                )
                .changed();
            if edited {
                *counter = crate::playback::world_clock_ticks(
                    day,
                    u8::try_from(hour).unwrap_or(0),
                    u8::try_from(minute).unwrap_or(0),
                );
                changed = true;
            }
        });
    }
    ui.horizontal_wrapped(|ui| {
        let mut second = clock.selected & 1 == 1;
        if ui
            .checkbox(&mut second, "The game is using the second clock")
            .changed()
        {
            clock.selected = u8::from(second);
            changed = true;
        }
        changed |= ui
            .checkbox(&mut clock.running[0], "Main clock is ticking")
            .changed();
        changed |= ui
            .checkbox(&mut clock.running[1], "Second clock is ticking")
            .changed();
        changed |= ui.checkbox(&mut clock.enabled, "Time passes").changed();
    });
    if changed {
        tab.dirty = true;
    }
}

fn last_page() -> u32 {
    (EVENT_FLAG_COUNT - 1) / FLAGS_PER_PAGE * FLAGS_PER_PAGE
}

fn page_of(index: u32) -> u32 {
    index / FLAGS_PER_PAGE * FLAGS_PER_PAGE
}

/// Parse the flag search box. Decimal or `0x` hex, the two forms the profile
/// file itself accepts for a value.
fn parse_flag(text: &str) -> Result<u32, String> {
    let text = text.trim();
    if text.is_empty() {
        return Err("type a flag number to find".to_owned());
    }
    let parsed = match text.strip_prefix("0x").or_else(|| text.strip_prefix("0X")) {
        Some(hex) => u32::from_str_radix(hex, 16),
        None => text.parse::<u32>(),
    }
    .map_err(|_| format!("“{text}” is not a flag number"))?;
    if parsed >= EVENT_FLAG_COUNT {
        return Err(format!(
            "there is no event flag {parsed}; the game has flags 0 to {}",
            EVENT_FLAG_COUNT - 1
        ));
    }
    Ok(parsed)
}

#[cfg(test)]
#[path = "../tests/unit/profile_tab/tests.rs"]
mod tests;
