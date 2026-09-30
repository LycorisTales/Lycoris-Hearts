use crate::{
    browser::{Job, JobKind, LoadingService, Update},
    catalog::{MapRow, ModelDetail, ModelRow, NAMED_MAP_FORMATS, SourceIdentity},
    config::RecentSources,
    cutscene_view::CutsceneState,
    effects_report::{self, GraphicsFacts, SceneFacts, SceneKind},
    map_view::{self, CameraPreset, LoadState, MapViewState},
    map_workspace,
    movie_view::MovieWorkspace,
    viewport::{self, SceneRequest},
};
use egui::{Key, Modifiers, Panel, Ui};
use lycoris_assets::terrain_shadow::PreparedVolumeDraw;
use lycoris_formats::catalog::{Category, PackageFacts};
use std::{collections::HashMap, path::PathBuf};

/// Whether the debug research tooling is compiled into this binary.
///
/// One predicate decides it everywhere — `any(debug_assertions, feature =
/// "debug-ui")` — so a `debug` build always carries the tooling, an ordinary
/// `--release` build carries none of it, and a release build that wants it asks
/// for `--features debug-ui`. It is a `cfg`, not a runtime flag: the inspector,
/// the diagnostics drawer and the per-picture placement/triangle/actor
/// read-outs are **absent from the binary** in a release build, not merely
/// hidden. This constant exists so a report and a test can state which build
/// they are looking at; the panels themselves are gated with `#[cfg]`.
pub const DEBUG_UI: bool = cfg!(any(debug_assertions, feature = "debug-ui"));

/// Width of the release side HUD panel.
const RELEASE_HUD_WIDTH: f32 = 260.0;

/// Which panels the shell draws this frame, as one line for the run log.
///
/// The fullscreen toggle has no second render path and therefore no second
/// picture, so a `--play-capture` PNG is byte-identical windowed and
/// fullscreen and cannot show the difference. The layout is the thing that
/// changes, so the layout is what the run states.
fn layout_state(active: Workspace, cutscene_fullscreen: bool, narrow: bool) -> String {
    if cutscene_fullscreen {
        return "cutscene fullscreen — the picture alone, letterboxed to its aspect over black; no header, browser, inspector, side HUD, transport or diagnostics drawer. F11 or Escape returns"
            .to_owned();
    }
    let mut panels = vec!["header".to_owned()];
    if narrow {
        panels.push("browser collapsed for this window size".to_owned());
    } else {
        panels.push("browser".to_owned());
    }
    if !DEBUG_UI && active == Workspace::Cutscenes && !narrow {
        panels.push("side HUD (tick, map, event, talk packet)".to_owned());
    }
    if !narrow && (DEBUG_UI || active.keeps_inspector_in_release()) {
        panels.push("inspector available".to_owned());
    }
    panels.push("transport".to_owned());
    if DEBUG_UI {
        panels.push("diagnostics drawer".to_owned());
    }
    format!(
        "{} · {} · header and transport wrap, so no horizontal scrolling is produced",
        if DEBUG_UI {
            "debug-ui build"
        } else {
            "release build, no debug-ui"
        },
        panels.join("; "),
    )
}

/// Which host owns the movie picture, and therefore which aspect setting and
/// which fullscreen state it is shown under.
///
/// The movie has two hosts. In the **Movies** workspace it is the user's own
/// selection and the workspace's own cinema mode. While an event script owns
/// the service the movie is the **event's** picture — the Cutscenes workspace
/// cuts between it and the 3-D picture — so it takes the event's aspect
/// setting and the event's fullscreen viewing state. It used to take neither:
/// it always drew at `MovieWorkspace`'s own default 4:3 and read
/// `movies.fullscreen`, which cutscene fullscreen never sets, so the movie's
/// status line was printed inside the picture and the picture itself was
/// placed as though the panel were still the windowed one.
fn movie_view_mode(
    active: Workspace,
    cutscenes: (lycoris_render::view::DisplayMode, bool),
    movies: (lycoris_render::view::DisplayMode, bool),
) -> crate::movie_view::MovieViewMode {
    let (display, picture_only) = match active {
        Workspace::Cutscenes => cutscenes,
        _ => movies,
    };
    crate::movie_view::MovieViewMode {
        display,
        picture_only,
    }
}

fn cutscene_picture_owns_display(active: Workspace, script_movie_owner: bool) -> bool {
    active == Workspace::Cutscenes && !script_movie_owner
}

/// The cutscene-only fullscreen state after one frame's keys.
///
/// F11 toggles, Escape leaves. Escape can only arrive here while the mode is
/// on — see `Shell::shortcuts` — so it never has to be told apart from the
/// message window's own Cancel.
const fn next_fullscreen(current: bool, f11: bool, escape: bool) -> bool {
    if f11 {
        !current
    } else if escape {
        false
    } else {
        current
    }
}

/// The Models workspace sections, in the order the browser shows them. Maps
/// keep their own workspace and are never listed here: `model_index` walks the
/// entity groups only, so `Category::Map` cannot occur among model rows.
/// Each entity row retains its engine category and identifier.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ModelSection {
    Characters,

    Enemies,
    Objects,
    /// Weapons have a separate tab matching `Category::Weapon`.
    Weapons,
    Effects,
    Other,
}
impl ModelSection {
    const ALL: [Self; 6] = [
        Self::Characters,
        Self::Enemies,
        Self::Objects,
        Self::Weapons,
        Self::Effects,
        Self::Other,
    ];
    fn label(self) -> &'static str {
        match self {
            Self::Characters => "Characters",
            Self::Enemies => "Enemies",
            Self::Objects => "Objects",
            Self::Weapons => "Weapons",
            Self::Effects => "Effects",
            Self::Other => "Other",
        }
    }
    /// The section a row belongs to: its loader category, and for characters
    /// the loader group (group 1 is the enemy band; every other character
    /// group is Characters).
    fn of(category: Category, group: Option<usize>) -> Self {
        match category {
            Category::Character if group == Some(1) => Self::Enemies,
            Category::Character => Self::Characters,
            Category::Object => Self::Objects,
            Category::Weapon => Self::Weapons,
            Category::Effect => Self::Effects,
            Category::Map | Category::Other => Self::Other,
        }
    }
    fn contains(self, row: &crate::catalog::ModelRow) -> bool {
        Self::of(row.category(), row.group()) == self
    }
}

/// Retained failure/notice lines. Diagnostics memory stays bounded.
const MAX_MESSAGES: usize = 64;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum Workspace {
    Models,
    Cutscenes,
    Maps,
    Profile,
    Audio,
    Movies,
    Tools,
}
impl Workspace {
    const ALL: [Self; 7] = [
        Self::Models,
        Self::Cutscenes,
        Self::Maps,
        Self::Profile,
        Self::Audio,
        Self::Movies,
        Self::Tools,
    ];
    fn label(self) -> &'static str {
        match self {
            Self::Models => "Models",
            Self::Cutscenes => "Cutscenes",
            Self::Maps => "Maps",
            Self::Profile => "Profile",
            Self::Audio => "Audio",
            Self::Movies => "Movies",
            Self::Tools => "Tools",
        }
    }
    fn description(self) -> &'static str {
        match self {
            Self::Models => "Models, animations, materials and attachments",
            Self::Cutscenes => "Events, synchronized playback and deterministic seeking",
            Self::Maps => "Maps, environment and exploration",
            Self::Profile => "Save profiles: party, stats, equipment, event flags, values, clock",
            Self::Audio => "Voices, music, sound effects and sequences",
            Self::Movies => "Movies and synchronized audio",
            Self::Tools => "Source inspection, archives, editing and research",
        }
    }
    /// The **Tools** workspace is research only, so a release build without the
    /// tooling does not offer it. Models, Maps, Cutscenes, Profile, Audio and
    /// Movies are the product and stay in every build.
    fn shown(self) -> bool {
        !matches!(self, Self::Tools) || DEBUG_UI
    }
    /// Whether this workspace's side panel is one of its own functions rather
    /// than research tooling.
    ///
    /// Models and Maps keep theirs in every build — node visibility, the
    /// environment and animation controls and the camera presets *are* those
    /// workspaces and remain available in release builds. The Cutscenes and Movies inspectors are research read-outs
    /// (actors, script counters, timing, digests) and compile out; what a
    /// release build shows beside the cutscene instead is [`crate::hud`].
    fn keeps_inspector_in_release(self) -> bool {
        matches!(self, Self::Models | Self::Maps)
    }
}

#[derive(Default)]
struct WorkspaceState {
    search: String,
    inspector: bool,
}

/// Render toggles the legacy viewer carried. Every one of them is pending in
/// this inspection path; they are shown disabled and labelled, never as if
/// they worked.
const PENDING_RENDER_OPTIONS: [(&str, &str); 12] = [
    ("Textures", "always on; first texture slot RGB only"),
    ("Vertex colour", "stored colours are not applied"),
    ("Shading", "neutral inspection shading only"),
    ("Wireframe", "no wireframe pipeline in the inspection path"),
    ("Lighting", "no authored light state is bound"),
    ("Backface cull", "per-record two-sided state is not carried"),
    ("Skeleton", "no skeleton overlay pass"),
    ("Bounds", "no bounds overlay pass"),
    ("Effects", "fully blended meshes are not separated"),
    (
        "Skinning",
        "physique deformation is applied unconditionally",
    ),
    ("Up axis", "inspection view maps game -Y up; not selectable"),
    (
        "Filter",
        "linear/repeat for inspection; console TEX1 state pending",
    ),
];

pub struct Shell {
    pub camera: crate::geometry_view::Camera,
    pub preview: Option<(egui::TextureId, String)>,
    active: Workspace,
    /// The window owns the audio-deadline redraw loop when the opt-in Mailbox
    /// pacer is enabled.  The shell must then stop asking egui for an
    /// immediate repaint on every ordinary Playing frame; preparation, seek
    /// progress and buffering remain UI work and keep their normal repaint
    /// requests.
    external_picture_pacing: bool,
    workspaces: [(Workspace, WorkspaceState); 7],
    /// Whether the research diagnostics drawer is expanded. Retained but
    /// unread in a release build, which has no drawer.
    #[cfg_attr(not(any(debug_assertions, feature = "debug-ui")), allow(dead_code))]
    diagnostics: bool,
    layout_generation: u64,

    source_input: String,
    source_path: Option<PathBuf>,
    source_picker: Option<crate::source_picker::SourcePicker>,
    identity: Option<SourceIdentity>,
    recent: RecentSources,

    service: LoadingService,
    interrupted: Option<Job>,
    /// Whether each workspace's index has already been asked for on this
    /// source, so an index that legitimately yields no rows is not restarted
    /// every frame.
    models_requested: bool,
    maps_requested: bool,

    models: Vec<ModelRow>,
    /// Which Models section the browser shows. Search applies inside it.
    model_section: ModelSection,
    model_by_address: HashMap<String, usize>,
    model_selection: Option<usize>,
    model_detail: Option<ModelDetail>,
    loaded_address: Option<String>,
    pending_address: Option<String>,
    /// The map `--show-map` named, until a source is attached.
    pending_map: Option<u32>,
    /// The Models workspace's own clip list, transport, camera pan, model
    /// transform and node visibility. It holds no GPU resource:
    /// `model_view::sync` does the uploading, as `map_view::sync` does for Maps.
    pub model_view: crate::model_view::ModelViewState,

    maps: Vec<MapRow>,
    map_by_id: HashMap<u32, usize>,
    map_selection: Option<usize>,
    /// The Maps workspace's own selection, environment and camera state. It
    /// holds no GPU resource: `map_view::sync` does the uploading.
    pub map_view: MapViewState,
    /// The registered native texture of the map viewing area, with its label.
    pub map_preview: Option<(egui::TextureId, String)>,
    volume_tree: String,
    volume_node: String,

    /// The Cutscenes workspace's own selection, transport and inspector state,
    /// and the one permitted real-time playback session. It holds no GPU
    /// resource: `cutscene_view::sync` does the uploading, exactly as
    /// `map_view::sync` does for Maps.
    pub cutscenes: CutsceneState,

    _media_output: crate::media_output::MediaOutput,
    /// The Movies workspace's source-backed catalog and bounded selected-row
    /// metadata. Playback remains one future shared service, so this browser
    /// owns no decoder or audio endpoint.
    movies: MovieWorkspace,

    graphics_facts: GraphicsFacts,
    scene: Option<SceneFacts>,
    scene_request: Option<SceneRequest>,
    volume_request: Option<Vec<PreparedVolumeDraw>>,
    camera_dirty: bool,

    /// The Profile workspace's edited document, its file list and the
    /// "apply to the next Play" binding. It owns no session and no GPU
    /// resource; the binding reaches playback through
    /// [`crate::session_profile::SessionProfiles::bind_next_play_profile`].
    profile_tab: crate::profile_tab::ProfileTab,
    /// The last side-HUD text a release build logged, so the log records every
    /// change once instead of every frame.
    logged_hud: Option<String>,
    /// How many HUD lines have been logged. Bounded: a run that changes its
    /// packet every tick must not turn the log into the transcript.
    logged_hud_count: usize,
    /// The script-owned movie's status line for this frame, refreshed once in
    /// [`Shell::show`] so the HUD can borrow it.
    ///
    /// `MovieWorkspace::status_line` builds a string and `HudFacts` borrows,
    /// so the frame's copy lives here rather than being rebuilt by every
    /// reader. `None` whenever no script movie is presenting — the movie row
    /// is absent from the HUD then, not blank.
    movie_status: Option<String>,

    failures: Vec<String>,
    notes: Vec<String>,
    browser_focus: bool,
    /// The last layout line logged, so a change of panels is recorded once.
    logged_layout: Option<String>,
    logged_progress: usize,
}

impl Default for Shell {
    fn default() -> Self {
        let mut cutscenes = CutsceneState::default();
        cutscenes.load_settings();
        let media_output = crate::media_output::MediaOutput::default();
        cutscenes.set_media_output(media_output.client());
        let mut map_view = MapViewState::default();
        map_view.set_texture_filter(cutscenes.settings.texture_filter);
        // The persisted minification mode, for every scene the shell builds.
        cutscenes.settings.texture_filtering.set_active();
        let mut movies = MovieWorkspace::default();
        movies.set_media_output(media_output.client());
        cutscenes.set_movie_bridge(movies.bridge());
        Self {
            camera: Default::default(),
            preview: None,
            active: Workspace::Models,
            external_picture_pacing: false,
            workspaces: Workspace::ALL.map(|workspace| {
                (
                    workspace,
                    WorkspaceState {
                        inspector: true,
                        ..Default::default()
                    },
                )
            }),
            diagnostics: false,
            layout_generation: 0,
            source_input: String::new(),
            source_path: None,
            source_picker: None,
            identity: None,
            recent: RecentSources::load(),
            service: LoadingService::default(),
            interrupted: None,
            models_requested: false,
            maps_requested: false,
            models: Vec::new(),
            model_section: ModelSection::Characters,
            model_by_address: HashMap::new(),
            model_selection: None,
            model_detail: None,
            loaded_address: None,
            pending_address: None,
            pending_map: None,
            model_view: Default::default(),
            maps: Vec::new(),
            map_by_id: HashMap::new(),
            map_selection: None,
            map_view,
            map_preview: None,
            volume_tree: String::new(),
            volume_node: String::new(),
            // Persisted audio and render settings are applied before the first
            // interactive Play or map/model upload.
            cutscenes,
            _media_output: media_output,
            movies,
            graphics_facts: GraphicsFacts::default(),
            scene: None,
            scene_request: None,
            volume_request: None,
            camera_dirty: false,
            profile_tab: Default::default(),
            logged_hud: None,
            logged_hud_count: 0,
            movie_status: None,
            failures: Vec::new(),
            notes: Vec::new(),
            browser_focus: false,
            logged_layout: None,
            logged_progress: 0,
        }
    }
}

// ---------------------------------------------------------------- application
impl Shell {
    /// Hand the playing-picture repaint edge to the window's audio pacer.
    ///
    /// This changes scheduling only. Transport controls, loading progress and
    /// every other workspace continue to request ordinary UI redraws.
    pub fn set_external_picture_pacing(&mut self, enabled: bool) {
        self.external_picture_pacing = enabled;
    }

    /// Only the event's scene picture uses audio-ready surface admission.
    /// A hidden event never gates another workspace. A script movie keeps its
    /// own decoder/audio repaint cadence, including
    /// the loading interval before its first texture is available.
    #[must_use]
    pub fn cutscene_picture_owns_display(&self) -> bool {
        cutscene_picture_owns_display(self.active, self.movies.script_picture_pending_or_owned())
    }

    /// Command-line playback must show the same Cutscenes view as interactive Play.
    pub fn show_cutscenes(&mut self) {
        self.active = Workspace::Cutscenes;
    }

    /// Open the Maps workspace on one map, the way `--movie` opens Movies on
    /// one movie.
    ///
    /// The selection does not wait for the map index: `start_map_scene` needs
    /// only the map id and the source path, so a named map prepares straight
    /// away and the corpus scan resumes behind it. That is also what makes this
    /// the shortest GUI check of the loading service — a map that reaches the
    /// screen is an `Update::MapScene` that survived its job's completion.
    pub fn show_map(&mut self, map: u32) {
        self.active = Workspace::Maps;
        self.pending_map = Some(map);
    }

    /// Start the map `--show-map` named, once a source is attached.
    fn ensure_pending_map(&mut self) {
        if self.source_path.is_none() {
            return;
        }
        let Some(map) = self.pending_map.take() else {
            return;
        };
        self.map_selection = self.map_by_id.get(&map).copied();
        if self.map_view.select(map) {
            self.start_map_scene(map);
        }
    }

    pub fn show_movie(&mut self, movie_id: u16) {
        self.active = Workspace::Movies;
        self.movies.request_auto_play(movie_id);
    }

    pub fn set_movie_decoder(&mut self, decoder: PathBuf) {
        self.cutscenes.settings.movie_decoder =
            crate::config::MovieDecoderSetting::Explicit(decoder);
    }

    pub fn attach_movie_source(&mut self, path: PathBuf) {
        self.source_path = Some(path.clone());
        self.movies.attach_source(path);
    }

    /// Select the source from `--game-path`/`--model` and begin loading.
    /// A command-line path is a starting point, not an identity claim: the
    /// build is still read from the source's own evidence.
    pub fn attach_source(&mut self, path: Option<PathBuf>, address: Option<String>) {
        let Some(path) = path else {
            return;
        };
        self.source_input = path.display().to_string();
        self.pending_address = address;
        self.open_source();
    }

    /// Record the adapter/surface facts the application actually created.
    pub fn set_graphics(&mut self, facts: GraphicsFacts) {
        self.graphics_facts = facts;
    }

    pub fn graphics_summary(&self) -> String {
        let facts = &self.graphics_facts;
        format!(
            "{} · {} · surface {} · {}x MSAA requested, {}x reported · offscreen {}x{}",
            facts.adapter,
            facts.actual_backend,
            facts.surface_format,
            facts.requested_samples,
            facts.obtained_samples,
            facts.offscreen_size[0],
            facts.offscreen_size[1],
        )
    }

    pub fn window_picture(&self) -> Option<(u64, egui::TextureId)> {
        match self.active {
            Workspace::Movies => self.movies.picture_stamp(),
            Workspace::Cutscenes if self.movies.has_script_owner() => self.movies.picture_stamp(),
            Workspace::Cutscenes => self
                .cutscenes
                .presenter
                .uploaded_tick()
                .zip(self.cutscenes.presenter.texture()),
            _ => None,
        }
    }

    pub fn movie_diagnostic_line(&mut self) -> String {
        self.movies.diagnostic_line()
    }

    /// Where a movie's wall time went: the presenter's own pacing figures
    /// beside the service's. A `--play` report adds it beside the movie line.
    pub fn movie_pacing_line(&mut self) -> String {
        self.movies.pacing_line()
    }

    /// A movie was requested during this session, manually or by a script. A
    /// `--play` report adds the movie diagnostic line only then.
    pub fn movie_was_requested(&mut self) -> bool {
        self.movies.movie_was_requested()
    }

    pub fn skip_script_movie(&mut self) {
        self.cutscenes.skip_movie();
        self.movies.skip_script_movie();
    }

    pub fn take_scene_request(&mut self) -> Option<SceneRequest> {
        self.scene_request.take()
    }
    pub fn take_volume_request(&mut self) -> Option<Vec<PreparedVolumeDraw>> {
        self.volume_request.take()
    }
    pub fn take_camera_dirty(&mut self) -> bool {
        std::mem::take(&mut self.camera_dirty)
    }
    /// Replace the displayed scene and restate the reduced-effects report.
    /// The report is logged on every scene change so a headless smoke run
    /// records the same list the header badge counts.
    pub fn set_scene(&mut self, scene: Option<SceneFacts>) {
        self.scene = scene;
        eprintln!("reduced effects: {}", self.effects_json());
    }
    /// Replace the Maps viewing area's picture and its reduced-effects facts.
    /// `None` clears both, so a failed build never leaves a stale picture
    /// claiming to be the selection.
    pub fn set_map_scene(
        &mut self,
        facts: Option<SceneFacts>,
        preview: Option<(egui::TextureId, String)>,
    ) {
        self.map_preview = preview;
        if facts.is_some() {
            eprintln!("reduced effects: {}", self.effects_json());
        }
    }
    /// A camera change redrew the map with no rebuild.
    pub fn note_map_camera(&mut self, summary: &str) {
        self.note(format!("map camera: {summary}"));
    }
    /// The Maps scene shadow pass ran: what it prepared and what it refused.
    pub fn note_map_shadows(&mut self, summary: &str) {
        self.note(format!("map shadows: {summary}"));
    }
    pub fn note_volume_preview(&mut self, packets: usize) {
        if let Some(scene) = &mut self.scene {
            scene.volume_preview_submitted = true;
        }
        self.note(format!(
            "static volume preview submitted: {packets} colour packets"
        ));
    }
    pub fn report_failure(&mut self, message: String) {
        self.failures.insert(0, message);
        self.failures.truncate(MAX_MESSAGES);
    }
    fn note(&mut self, message: String) {
        self.notes.insert(0, message);
        self.notes.truncate(MAX_MESSAGES);
    }

    /// The scene the active workspace displays. Each workspace keeps its own
    /// viewing area, so the badge counts what is on screen rather than
    /// whichever scene was uploaded last.
    fn active_scene(&self) -> Option<&SceneFacts> {
        match self.active {
            Workspace::Maps => self.map_view.facts(),
            Workspace::Movies => None,
            _ => self.scene.as_ref(),
        }
    }
    /// The machine-readable reduced-effects report for the shown scene.
    pub fn effects_json(&self) -> String {
        effects_report::to_json(&self.graphics_facts, self.active_scene())
    }
    fn effects(&self) -> Vec<effects_report::ReducedEffect> {
        effects_report::report(&self.graphics_facts, self.active_scene())
    }
}

// --------------------------------------------------------------- loading flow
impl Shell {
    fn pick_source(&mut self, kind: crate::source_picker::SourceKind) {
        if self.source_picker.is_some() {
            return;
        }
        let initial = if self.source_input.trim().is_empty() {
            self.recent.entries().first().map_or("", String::as_str)
        } else {
            self.source_input.trim()
        };
        match crate::source_picker::SourcePicker::open(std::path::Path::new(initial), kind) {
            Ok(picker) => self.source_picker = Some(picker),
            Err(error) => self.report_failure(format!("Open source: {error}")),
        }
    }

    fn poll_source_picker(&mut self, ctx: &egui::Context) {
        let result = self.source_picker.as_mut().and_then(|picker| picker.poll());
        if let Some(result) = result {
            self.source_picker = None;
            match result {
                Ok(Some(path)) => {
                    self.source_input = path.display().to_string();
                    self.pending_address = None;
                    self.open_source();
                }
                Ok(None) => {}
                Err(error) => self.report_failure(format!("Open source: {error}")),
            }
        }
        if self.source_picker.is_some() {
            ctx.request_repaint_after(std::time::Duration::from_millis(100));
        }
    }

    fn open_source(&mut self) {
        let path = PathBuf::from(self.source_input.trim());
        if self.source_input.trim().is_empty() {
            self.report_failure("no source path entered".into());
            return;
        }
        self.recent.remember(self.source_input.trim());
        self.source_path = Some(path.clone());
        self.movies.attach_source(path.clone());
        self.identity = None;
        self.models.clear();
        self.model_by_address.clear();
        self.model_selection = None;
        self.model_detail = None;
        self.loaded_address = None;
        self.maps.clear();
        self.map_by_id.clear();
        self.map_selection = None;
        self.interrupted = None;
        self.models_requested = false;
        self.maps_requested = false;
        if let Some(address) = self.pending_address.clone() {
            self.service.start(Job::Package { path, address });
        }
        // Otherwise `ensure_index` starts the active workspace's index as soon
        // as the coordinator is free.
    }

    /// Start the active workspace's index once the coordinator is free.
    /// Only one index runs at a time, and one that produced no rows is not
    /// restarted every frame.
    fn ensure_index(&mut self) {
        if self.service.busy() || self.interrupted.is_some() {
            return;
        }
        let Some(path) = self.source_path.clone() else {
            return;
        };
        match self.active {
            Workspace::Models if !self.models_requested => {
                self.models_requested = true;
                self.service.start(Job::Models { path });
            }
            Workspace::Maps if !self.maps_requested => {
                self.maps_requested = true;
                self.service.start(Job::Maps { path });
            }
            _ => {}
        }
    }

    fn start(&mut self, job: Job) {
        if self.service.busy()
            && let Some(kind) = self.service.kind()
            && !matches!(kind, JobKind::Package | JobKind::MapScene)
            && let Some(path) = self.source_path.clone()
        {
            // One coordinator: taking the source for a selection interrupts a
            // corpus scan. Remember it so the user can resume rather than
            // silently losing the scan.
            self.interrupted = Some(match kind {
                JobKind::ModelIndex => Job::Models { path },
                JobKind::MapIndex => Job::Maps { path },
                // Both are selections, not corpus scans, and were excluded
                // above; nothing is remembered for them.
                JobKind::Package | JobKind::MapScene => return,
            });
        }
        self.service.start(job);
    }

    fn drain(&mut self) {
        match self.service.progress() {
            Some((done, total)) if done >= self.logged_progress + 100 => {
                self.logged_progress = done;
                eprintln!("loading progress: {done}/{total}; Cancel is available in the browser");
            }
            None => self.logged_progress = 0,
            _ => {}
        }
        for update in self.service.poll() {
            match update {
                Update::Identity(identity) => {
                    eprintln!(
                        "source identified: {} {} from {} evidence item(s)",
                        identity.build,
                        identity.product_code,
                        identity.evidence.len()
                    );
                    // The Cutscenes workspace needs the build to classify the
                    // packages its loading service reads, and it enumerates
                    // events itself rather than through this coordinator, so it
                    // is told as soon as the source's own evidence names one.
                    if let Some(path) = self.source_path.clone() {
                        self.cutscenes.attach_source(path, identity.build_kind);
                    }
                    self.identity = Some(*identity);
                }
                Update::ModelIndex(rows) => {
                    eprintln!(
                        "models browser: {} kind-0 entity packages listed",
                        rows.len()
                    );
                    self.model_by_address = rows
                        .iter()
                        .enumerate()
                        .map(|(index, row)| (row.address.clone(), index))
                        .collect();
                    self.models = rows;
                }
                Update::ModelStructure { address, result } => {
                    if let Some(row) = self
                        .model_by_address
                        .get(&address)
                        .and_then(|index| self.models.get_mut(*index))
                    {
                        match result {
                            Ok(structure) => row.structure = Some(structure),
                            Err(error) => row.error = Some(error),
                        }
                    }
                }
                Update::MapIndex(rows) => {
                    eprintln!("maps browser: {} map archives listed", rows.len());
                    self.map_by_id = rows
                        .iter()
                        .enumerate()
                        .map(|(index, row)| (row.map, index))
                        .collect();
                    self.maps = rows;
                }
                Update::MapSlots { map, result } => {
                    if let Some(row) = self
                        .map_by_id
                        .get(&map)
                        .and_then(|index| self.maps.get_mut(*index))
                    {
                        match result {
                            Ok((present, slots)) => {
                                row.present_slots = present;
                                row.slots = Some(slots);
                            }
                            Err(error) => row.error = Some(error),
                        }
                    }
                }
                Update::Package {
                    address,
                    bytes,
                    detail,
                } => {
                    match detail {
                        Ok(detail) => self.model_detail = Some(*detail),
                        Err(error) => {
                            self.model_detail = None;
                            self.report_failure(format!("{address}: {error}"));
                        }
                    }
                    self.loaded_address = Some(address.clone());
                    self.camera = Default::default();
                    self.scene_request = Some(SceneRequest {
                        address,
                        bytes,
                        kind: SceneKind::Model,
                        texture_filter: self.cutscenes.settings.texture_filter,
                    });
                }
                Update::MapScene { map, result } => {
                    match &result {
                        Ok(prepared) => {
                            eprintln!("maps browser: map {map} prepared — {}", prepared.summary())
                        }
                        Err(error) => eprintln!("maps browser: map {map} refused — {error}"),
                    }
                    if let Err(error) = &result {
                        self.report_failure(format!("map {map}: {error}"));
                    }
                    self.map_view.finish(map, result);
                }
                Update::VolumePreview { result } => match result {
                    Ok(draws) => self.volume_request = Some(draws),
                    Err(error) => self.report_failure(format!("static volume preview: {error}")),
                },
                Update::Failed(message) => self.report_failure(message),
                Update::Finished { cancelled } => {
                    if cancelled {
                        self.note("loading job cancelled".into());
                    }
                    eprintln!(
                        "loading job finished (cancelled {cancelled}): models {}/{} scanned, {} refused; maps {}/{} scanned, {} refused; {} job failures",
                        self.models
                            .iter()
                            .filter(|row| row.structure.is_some())
                            .count(),
                        self.models.len(),
                        self.models.iter().filter(|row| row.error.is_some()).count(),
                        self.maps.iter().filter(|row| row.slots.is_some()).count(),
                        self.maps.len(),
                        self.maps.iter().filter(|row| row.error.is_some()).count(),
                        self.failures.len()
                    );
                    self.pending_address = None;
                    if let Some(job) = self.interrupted.take() {
                        self.service.start(job);
                    }
                }
            }
        }
    }

    fn select_model(&mut self, index: usize) {
        self.model_selection = Some(index);
        let Some(row) = self.models.get(index) else {
            return;
        };
        // A selection made outside the browser (`--model`, a resumed address)
        // must land in a visible section rather than vanish behind a tab.
        self.model_section = ModelSection::of(row.category(), row.group());
        let address = row.address.clone();
        if self.loaded_address.as_deref() == Some(address.as_str()) {
            return;
        }
        let Some(path) = self.source_path.clone() else {
            return;
        };
        self.model_detail = None;
        self.start(Job::Package { path, address });
    }

    /// Select a map row and, when it is a new selection, start its preparation
    /// on the loading service. Nothing decodes on the UI thread.
    fn select_map(&mut self, index: usize) {
        self.map_selection = Some(index);
        let Some(map) = self.maps.get(index).map(|row| row.map) else {
            return;
        };
        if !self.map_view.select(map) {
            return;
        }
        self.start_map_scene(map);
    }

    fn start_map_scene(&mut self, map: u32) {
        let Some(path) = self.source_path.clone() else {
            self.report_failure("a map scene needs a selected source".into());
            return;
        };
        self.start(Job::MapScene {
            path,
            map,
            controls: Box::new(self.map_view.controls),
        });
    }

    /// Re-run the preparation the environment controls just invalidated.
    fn restart_map_scene(&mut self) {
        if let Some(map) = self.map_view.requested() {
            self.start_map_scene(map);
        }
    }

    fn request_volume_preview(&mut self) {
        let (Some(path), Some(map_index)) = (self.source_path.clone(), self.map_selection) else {
            self.report_failure("static volume preview needs a source and a selected map".into());
            return;
        };
        let (Some(map), Some(address)) = (
            self.maps.get(map_index).map(|row| row.map),
            self.loaded_address.clone(),
        ) else {
            self.report_failure(
                "static volume preview needs a model loaded in the Models workspace".into(),
            );
            return;
        };
        let (Ok(tree), Ok(node)) = (
            self.volume_tree.trim().parse::<usize>(),
            self.volume_node.trim().parse::<usize>(),
        ) else {
            self.report_failure(
                "static volume preview needs an explicit FSS tree segment and node index".into(),
            );
            return;
        };
        self.start(Job::VolumePreview {
            path,
            map,
            model_address: address,
            tree,
            node,
        });
    }
}

// ------------------------------------------------------------------------ UI
impl Shell {
    pub fn show(&mut self, root: &mut Ui) {
        self.poll_source_picker(root.ctx());
        self.drain();
        self.movies.poll();
        self.movies.poll_auto_play(&self.cutscenes.settings);
        self.movies.poll_script_requests(&self.cutscenes.settings);
        self.movies.poll_playback(root.ctx());
        let cutscene_phase = self.cutscenes.status().map(|status| status.phase);
        self.movies.sync_script_phase(cutscene_phase.as_ref());
        // The movie's status line, refreshed once for this frame. It is a
        // status line, so it goes to the side HUD and the run log with the
        // rest of them; `MovieWorkspace::central` no longer paints it inside
        // the picture, in any build or mode.
        self.movie_status = self
            .movies
            .script_movie_active()
            .then(|| self.movies.status_line())
            .flatten();
        if let Some(choice) = self.movies.take_decoder_choice() {
            match choice {
                Ok(path) => {
                    self.cutscenes.settings.movie_decoder =
                        crate::config::MovieDecoderSetting::Explicit(path);
                    self.cutscenes.settings.save();
                }
                Err(message) if message != "decoder selection cancelled" => {
                    self.report_failure(message)
                }
                Err(_) => {}
            }
        }
        if self.identity.is_none()
            && let Some(identity) = self.movies.source_identity().cloned()
        {
            if let Some(path) = self.source_path.clone() {
                self.cutscenes.attach_source(path, identity.build_kind);
            }
            self.identity = Some(identity);
        }
        self.ensure_pending_map();
        self.ensure_index();

        if self.active == Workspace::Maps
            && self.map_view.animation.playing
            && self.map_view.state() == LoadState::Ready
        {
            self.map_view.animation.ticks = self
                .map_view
                .animation
                .ticks
                .saturating_add(1)
                .min(map_workspace::MAX_REPLAY_TICKS);
            self.map_view.apply_animation();
            root.ctx().request_repaint();
        }
        if self.service.busy()
            || self.scene_request.is_some()
            || self.volume_request.is_some()
            || self.map_view.needs_build()
            || self.movies.busy()
        {
            // Application-owned scheduling: a redraw is requested because
            // loading progressed, never to advance any simulation.
            root.ctx().request_repaint();
        }
        let width = root.available_width();
        let narrow = width < 1000.0;
        let cutscene_fullscreen = self.active == Workspace::Cutscenes && self.cutscenes.fullscreen;
        let layout = format!(
            "layout: {:.0}x{:.0} logical points; {}",
            width,
            root.available_height(),
            layout_state(self.active, cutscene_fullscreen, narrow),
        );
        if self.logged_layout.as_deref() != Some(layout.as_str()) {
            eprintln!("{layout}");
            self.logged_layout = Some(layout);
        }
        // A playing session must keep the presenter collecting pictures, so the
        // application asks for the next redraw. This requests a *redraw*; it
        // advances no Run, and the picture it collects was produced by a Run the
        // simulation worker had already executed.
        let externally_paced_cutscene =
            self.external_picture_pacing && self.cutscene_picture_owns_display();
        let request_active_repaint = if externally_paced_cutscene {
            self.cutscenes
                .runtime
                .as_ref()
                .and_then(crate::cutscene_view::PlaybackRuntime::presentation_status)
                .is_some_and(|status| {
                    matches!(
                        status.phase,
                        crate::simulation_worker::PresentationPhase::Seeking
                            | crate::simulation_worker::PresentationPhase::Buffering
                    )
                })
        } else {
            self.cutscenes
                .status()
                .is_some_and(|status| status.phase.is_active())
        };
        if request_active_repaint {
            root.ctx().request_repaint();
        }
        self.shortcuts(root);
        self.push_profile_binding();
        self.log_hud();
        // Requirement 2: **cutscene-only fullscreen**. The toggle shows the
        // cutscene picture and nothing else — no header, no browser, no
        // inspector, no transport, no label — letterboxed to its own aspect
        // over black by `CutsceneState::central`. It is the same presenter
        // texture the windowed view draws: there is no second render path, and
        // no picture is prepared differently because the mode is on. F11 and
        // Escape leave it (`Self::shortcuts`), and the transport's own
        // "Fullscreen" toggle is the button.
        if self.active == Workspace::Cutscenes && self.cutscenes.fullscreen {
            egui::CentralPanel::default()
                .frame(egui::Frame::NONE.fill(egui::Color32::BLACK))
                .show(root, |ui| self.central(ui));
            return;
        }
        // The Movies workspace's cinema mode retains its transport strip.
        if self.active == Workspace::Movies && self.movies.fullscreen {
            let key = (self.active, self.layout_generation);
            Panel::bottom(egui::Id::new((key, "transport"))).show(root, |ui| {
                self.movies.transport(ui, &self.cutscenes.settings);
            });
            egui::CentralPanel::default().show(root, |ui| self.central(ui));
            return;
        }
        self.header(root);
        #[cfg(any(debug_assertions, feature = "debug-ui"))]
        self.diagnostics_drawer(root);
        let key = (self.active, self.layout_generation);
        if !narrow {
            Panel::left(egui::Id::new((key, "browser")))
                .default_size(300.0)
                .resizable(true)
                .show(root, |ui| self.browser(ui));
        }
        // Release: the Cutscenes workspace has no inspector at all. What sits
        // beside the picture instead is the side HUD — the tick, the loaded
        // map, the event number and the talk packet while one is open — drawn
        // in its own panel, never over the picture.
        if !DEBUG_UI && self.active == Workspace::Cutscenes && !narrow {
            Panel::right(egui::Id::new((key, "hud")))
                .default_size(RELEASE_HUD_WIDTH)
                .resizable(true)
                .show(root, |ui| self.release_hud(ui));
        }
        let inspector = (DEBUG_UI || self.active.keeps_inspector_in_release())
            && self
                .workspaces
                .iter()
                .find(|(workspace, _)| *workspace == self.active)
                .is_some_and(|(_, state)| state.inspector);
        if inspector && !narrow {
            Panel::right(egui::Id::new((key, "inspector")))
                .default_size(320.0)
                .resizable(true)
                .show(root, |ui| self.inspector(ui));
        }
        // Created after the side panels so transport sits directly below the
        // viewing area rather than spanning the window.
        Panel::bottom(egui::Id::new((key, "transport")))
            .show(root, |ui| self.transport(ui, narrow));
        egui::CentralPanel::default().show(root, |ui| self.central(ui));
    }

    fn shortcuts(&mut self, ui: &mut Ui) {
        let reset = ui.input_mut(|input| input.consume_key(Modifiers::COMMAND, Key::Num0));
        if reset {
            self.reset_layout();
        }
        // Cutscene-only fullscreen: F11 toggles it, F11 or Escape leaves it.
        let f11 = ui.input_mut(|input| input.consume_key(Modifiers::NONE, Key::F11));
        let fullscreen = match self.active {
            Workspace::Cutscenes => Some(&mut self.cutscenes.fullscreen),
            Workspace::Movies => Some(&mut self.movies.fullscreen),
            _ => None,
        };
        if let Some(flag) = fullscreen {
            let escape =
                *flag && ui.input_mut(|input| input.consume_key(Modifiers::NONE, Key::Escape));
            *flag = next_fullscreen(*flag, f11, escape);
        }
    }

    fn push_profile_binding(&mut self) {
        let bound = self.profile_tab.binding();
        self.cutscenes.profiles.bind_next_play_profile(bound);
    }

    /// The facts the release side HUD is built from, all read from what the
    /// pipeline has actually presented.
    fn hud_facts(&self) -> crate::hud::HudFacts<'_> {
        let runtime = self.cutscenes.runtime.as_ref();
        crate::hud::HudFacts {
            tick: runtime.map(|runtime| runtime.status().tick.0),
            event: runtime.map(|runtime| {
                runtime
                    .status()
                    .current_event
                    .unwrap_or((runtime.request.file, runtime.request.script))
            }),
            map: self.cutscenes.presenter.last_map(),
            message: self.cutscenes.presenter.last_message(),
            movie: self.movie_status.as_deref(),
        }
    }

    /// Record the side HUD's own text whenever it changes.
    ///
    /// A release capture is a picture with no GUI in it, so the evidence for
    /// "what release shows beside the cutscene" has to be the text itself. It
    /// is logged in both builds -- the numbers are the same ones the debug
    /// read-outs print -- once per change and at most `LIMIT` times, so a run
    /// whose packet moves every tick cannot turn the log into a transcript.
    fn log_hud(&mut self) {
        const LIMIT: usize = 64;
        if self.active != Workspace::Cutscenes || self.logged_hud_count >= LIMIT {
            return;
        }
        let line = crate::hud::log_line(&self.hud_facts());
        if self.logged_hud.as_deref() == Some(line.as_str()) {
            return;
        }
        eprintln!("{line}");
        self.logged_hud = Some(line);
        self.logged_hud_count += 1;
    }

    /// What a release build shows beside the cutscene: the tick, the loaded
    /// map, the event number and the talk packet while one is open. Nothing is
    /// drawn over the picture, and nothing here is a research read-out -- the
    /// placement, triangle, actor and probe lines are not in this binary.
    fn release_hud(&mut self, ui: &mut Ui) {
        let lines = crate::hud::lines(&self.hud_facts());
        ui.heading("Playback");
        ui.separator();
        for line in lines {
            ui.label(line);
        }
    }

    fn reset_layout(&mut self) {
        self.layout_generation = self.layout_generation.wrapping_add(1);
        for (_, state) in &mut self.workspaces {
            state.inspector = true;
            state.search.clear();
        }
        self.diagnostics = false;
        self.model_section = ModelSection::Characters;
        self.camera = Default::default();
        self.camera_dirty = true;
        // The Maps workspace keeps its own camera, so the reset covers it too:
        // orbit, free-fly and the preset all return to their defaults. The
        // prepared map and the environment controls are a selection, not
        // layout, and are left alone.
        self.map_view.orbit = Default::default();
        self.map_view.free_fly = Default::default();
        let _ = self.map_view.set_preset(CameraPreset::Orbit);
    }

    fn header(&mut self, root: &mut Ui) {
        Panel::top("header").show(root, |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.strong("LYCORIS TALES");
                ui.separator();
                ui.label("Source");
                if ui
                    .add_enabled(self.source_picker.is_none(), egui::Button::new("Open…"))
                    .on_hover_text("Choose a game ISO")
                    .clicked()
                {
                    self.pick_source(crate::source_picker::SourceKind::Iso);
                }
                if ui
                    .add_enabled(self.source_picker.is_none(), egui::Button::new("Folder…"))
                    .on_hover_text("Choose an extracted game folder")
                    .clicked()
                {
                    self.pick_source(crate::source_picker::SourceKind::Folder);
                }
                ui.add_enabled_ui(self.source_picker.is_none(), |ui| {
                    ui.menu_button("Recent", |ui| {
                        if self.recent.entries().is_empty() {
                            ui.weak("no recent sources");
                        }
                        for entry in self.recent.entries().to_vec() {
                            if ui.button(&entry).clicked() {
                                self.source_input = entry;
                                self.pending_address = None;
                                self.open_source();
                                ui.close();
                            }
                        }
                    });
                });
                if let Some(path) = &self.source_path {
                    let name = path
                        .file_name()
                        .unwrap_or(path.as_os_str())
                        .to_string_lossy();
                    ui.add(egui::Label::new(name).truncate())
                        .on_hover_text(path.display().to_string());
                }
                ui.separator();
                match &self.identity {
                    Some(identity) => {
                        ui.label(format!("{} · {}", identity.build, identity.product_code))
                            .on_hover_text(identity.evidence.join("\n"));
                    }
                    None => {
                        ui.weak(if self.source_path.is_some() {
                            "identifying build…"
                        } else {
                            "no source selected"
                        });
                    }
                }
                ui.separator();
                #[cfg(any(debug_assertions, feature = "debug-ui"))]
                {
                    let effects = self.effects().len();
                    if ui
                        .button(format!("reduced effects: {effects}"))
                        .on_hover_text(
                            "Effects this renderer does not produce for the shown scene. Click to open the diagnostics drawer.",
                        )
                        .clicked()
                    {
                        self.diagnostics = true;
                    }
                }
                self.settings_menu(ui);
            });
            ui.add_space(4.0);
            ui.horizontal_wrapped(|ui| {
                for workspace in Workspace::ALL
                    .into_iter()
                    .filter(|workspace| workspace.shown())
                {
                    ui.selectable_value(&mut self.active, workspace, workspace.label());
                }
                ui.separator();
                let Some((_, state)) = self
                    .workspaces
                    .iter_mut()
                    .find(|(workspace, _)| *workspace == self.active)
                else {
                    return;
                };
                let search = ui.add(
                    egui::TextEdit::singleline(&mut state.search)
                        .desired_width(200.0)
                        .hint_text("Search ids, addresses, counts"),
                );
                if ui.input_mut(|input| input.consume_key(Modifiers::COMMAND, Key::F)) {
                    search.request_focus();
                }
                if search.has_focus() {
                    self.browser_focus = false;
                }
                ui.weak("segments:9 · fps:3 · fps:* · RLF2");
            });
        });
    }

    fn settings_menu(&mut self, ui: &mut Ui) {
        ui.menu_button("Settings", |ui| {
            if ui.button("Dark theme").clicked() {
                ui.ctx().set_visuals(egui::Visuals::dark());
            }
            if ui.button("Light theme").clicked() {
                ui.ctx().set_visuals(egui::Visuals::light());
            }
            ui.separator();
            let mut scale = ui.ctx().zoom_factor();
            if ui
                .add(egui::Slider::new(&mut scale, 0.75..=2.0).text("Interface scale"))
                .changed()
            {
                ui.ctx().set_zoom_factor(scale);
            }
            ui.separator();
            ui.label("Texture filtering");
            let before = self.cutscenes.settings.texture_filter;
            ui.horizontal(|ui| {
                ui.selectable_value(
                    &mut self.cutscenes.settings.texture_filter,
                    crate::materials::TextureFilter::Bilinear,
                    crate::materials::TextureFilter::Bilinear.label(),
                );
                ui.selectable_value(
                    &mut self.cutscenes.settings.texture_filter,
                    crate::materials::TextureFilter::Nearest,
                    crate::materials::TextureFilter::Nearest.label(),
                );
            });
            if before != self.cutscenes.settings.texture_filter {
                self.cutscenes.settings.save();
                self.cutscenes.apply_settings();
                self.map_view
                    .set_texture_filter(self.cutscenes.settings.texture_filter);
                self.preview = None;
                self.map_preview = None;
                self.camera_dirty = true;
            }
            ui.weak("Applies to 3-D maps, characters and particles.");
            ui.label("Minification (texture anti-aliasing)");
            let before_filtering = self.cutscenes.settings.texture_filtering;
            egui::ComboBox::from_id_salt("texture_filtering")
                .selected_text(before_filtering.label())
                .show_ui(ui, |ui| {
                    for mode in crate::materials::TextureFiltering::ALL {
                        ui.selectable_value(
                            &mut self.cutscenes.settings.texture_filtering,
                            mode,
                            mode.label(),
                        );
                    }
                });
            if before_filtering != self.cutscenes.settings.texture_filtering {
                self.cutscenes.settings.texture_filtering.set_active();
                self.cutscenes.settings.save();
                self.cutscenes.apply_settings();
                self.cutscenes.presenter.reset_measurements();
                self.map_view.invalidate_scene();
                self.preview = None;
                self.map_preview = None;
                self.camera_dirty = true;
            }
            ui.weak(
                "Console is the GS's own sampling (TEX1 MXL = 0, no mips). The others build a mip chain at upload; particles keep the console sampler.",
            );
            ui.separator();
            if ui.button("Reset layout (Ctrl+0)").clicked() {
                self.reset_layout();
            }
            ui.label("F11 fullscreen · Esc leave fullscreen · Ctrl+F search");
            ui.label("Browser: Up/Down/Home/End/PageUp/PageDown, Enter opens");
            ui.separator();
            ui.weak("Backend is chosen with --backend before startup and never switched here.");
        });
    }

    fn job_bar(&mut self, ui: &mut Ui) {
        if let Some((done, total)) = self.service.progress() {
            let kind = self.service.kind().map_or("Loading", JobKind::label);
            ui.horizontal_wrapped(|ui| {
                let fraction = if total == 0 {
                    0.0
                } else {
                    done as f32 / total as f32
                };
                ui.add(
                    egui::ProgressBar::new(fraction)
                        .desired_width(140.0)
                        .text(format!("{kind}: {done}/{total}")),
                );
                if ui.button("Cancel").clicked() {
                    self.service.cancel();
                    self.interrupted = None;
                }
            });
        } else if let Some(path) = self.source_path.clone() {
            ui.horizontal_wrapped(|ui| {
                let job = match self.active {
                    Workspace::Maps => Job::Maps { path },
                    _ => Job::Models { path },
                };
                if ui.button("Rescan").clicked() {
                    self.service.start(job);
                }
                if let Some(pending) = self.interrupted.take() {
                    if ui.button("Resume interrupted scan").clicked() {
                        self.service.start(pending);
                    } else {
                        self.interrupted = Some(pending);
                    }
                }
            });
        }
    }

    fn browser(&mut self, ui: &mut Ui) {
        ui.heading(self.active.label());
        if self.active != Workspace::Movies {
            self.job_bar(ui);
        }
        ui.separator();
        match self.active {
            Workspace::Models => self.model_browser(ui),
            Workspace::Maps => self.map_browser(ui),
            Workspace::Profile => {
                let bound = self
                    .cutscenes
                    .profiles
                    .next_play_profile_name()
                    .map(str::to_owned);
                // The read-only profiles the page lists first, and the one the
                // next Play clones before any binding is applied.
                let presets = self.cutscenes.profiles.presets();
                let base = self.cutscenes.profiles.base_profile_display();
                self.profile_tab.live = self.live_profile_view();
                crate::profile_tab::browser(
                    &mut self.profile_tab,
                    ui,
                    &presets,
                    bound.as_deref(),
                    base,
                );
            }
            Workspace::Cutscenes => self.cutscenes.browser(ui),
            Workspace::Movies => {
                let search = self.search_text();
                self.movies.browser(ui, &search);
            }
            workspace => {
                ui.weak(format!(
                    "{} browsing is not implemented in this milestone.",
                    workspace.label()
                ));
            }
        }
    }

    fn search_text(&self) -> String {
        self.workspaces
            .iter()
            .find(|(workspace, _)| *workspace == self.active)
            .map(|(_, state)| state.search.clone())
            .unwrap_or_default()
    }

    /// Arrow/Home/End/PageUp/PageDown/Enter over a filtered list.
    /// Returns the new position and whether Enter was pressed.
    fn navigate(ui: &mut Ui, focused: bool, position: usize, length: usize) -> (usize, bool) {
        if !focused || length == 0 || ui.ctx().memory(|memory| memory.focused()).is_some() {
            return (position, false);
        }
        let mut position = position.min(length - 1);
        let mut open = false;
        ui.input_mut(|input| {
            let step = |current: usize, delta: isize| -> usize {
                let next = current as isize + delta;
                next.clamp(0, length as isize - 1) as usize
            };
            if input.consume_key(Modifiers::NONE, Key::ArrowDown) {
                position = step(position, 1);
            }
            if input.consume_key(Modifiers::NONE, Key::ArrowUp) {
                position = step(position, -1);
            }
            if input.consume_key(Modifiers::NONE, Key::PageDown) {
                position = step(position, 10);
            }
            if input.consume_key(Modifiers::NONE, Key::PageUp) {
                position = step(position, -10);
            }
            if input.consume_key(Modifiers::NONE, Key::Home) {
                position = 0;
            }
            if input.consume_key(Modifiers::NONE, Key::End) {
                position = length - 1;
            }
            if input.consume_key(Modifiers::NONE, Key::Enter) {
                open = true;
            }
        });
        (position, open)
    }

    /// The source and the row the Models workspace is showing, for
    /// `model_view::sync`. Cloned rather than borrowed because the sync runs
    /// with the whole shell mutably borrowed.
    pub fn model_context(&self) -> Option<(PathBuf, ModelRow)> {
        let path = self.source_path.clone()?;
        let row = self
            .model_selection
            .and_then(|index| self.models.get(index))
            .cloned()?;
        Some((path, row))
    }

    fn model_browser(&mut self, ui: &mut Ui) {
        if self.models.is_empty() {
            ui.weak(if self.source_path.is_some() {
                "Enumerating kind-0 entity packages through the datacenter…"
            } else {
                "Select a game folder or ISO in the header."
            });
            return;
        }
        // Sections come from the loader formula each file number falls under;
        // the counts are of this source's own rows, not of a band's width.
        let active = self.model_section;
        let mut chosen = active;
        ui.horizontal_wrapped(|ui| {
            for section in ModelSection::ALL {
                let count = self
                    .models
                    .iter()
                    .filter(|row| section.contains(row))
                    .count();
                let conflicts = self
                    .models
                    .iter()
                    .filter(|row| section.contains(row) && row.has_conflict())
                    .count();
                let mut label = format!("{} ({count})", section.label());
                if conflicts != 0 {
                    label.push_str(&format!(" · {conflicts} conflict"));
                }
                let response = ui.selectable_label(section == active, label);
                if response.clicked() {
                    chosen = section;
                }
                if let Some(row) = self.models.iter().find(|row| section.contains(row)) {
                    response.on_hover_text(row.classification.evidence);
                }
            }
        });
        if chosen != active {
            self.model_section = chosen;
        }
        let section = self.model_section;
        let query = self.search_text();
        let filtered: Vec<usize> = self
            .models
            .iter()
            .enumerate()
            .filter(|(_, row)| section.contains(row) && row.matches(&query))
            .map(|(index, _)| index)
            .collect();
        let in_category = self
            .models
            .iter()
            .filter(|row| section.contains(row))
            .count();
        ui.weak(format!(
            "{} of {} {} · {} of {} packages scanned",
            filtered.len(),
            in_category,
            section.label().to_lowercase(),
            self.models
                .iter()
                .filter(|row| row.structure.is_some() || row.error.is_some())
                .count(),
            self.models.len(),
        ));
        let current = self
            .model_selection
            .and_then(|selected| filtered.iter().position(|index| *index == selected))
            .unwrap_or(0);
        let (position, open) = Self::navigate(ui, self.browser_focus, current, filtered.len());
        if position != current
            && let Some(index) = filtered.get(position).copied()
        {
            self.select_model(index);
        }
        if open && let Some(index) = filtered.get(position).copied() {
            self.select_model(index);
        }
        let row_height = ui.text_style_height(&egui::TextStyle::Body) + 4.0;
        let mut clicked = None;
        egui::ScrollArea::vertical()
            .auto_shrink([false, false])
            .show_rows(ui, row_height, filtered.len(), |ui, range| {
                for slot in range {
                    let Some(index) = filtered.get(slot).copied() else {
                        continue;
                    };
                    let Some(row) = self.models.get(index) else {
                        continue;
                    };
                    let selected = self.model_selection == Some(index);
                    let mut text = egui::RichText::new(row.label());
                    if row.error.is_some() {
                        text = text.color(egui::Color32::from_rgb(220, 140, 120));
                    } else if row.has_conflict() {
                        text = text.color(egui::Color32::from_rgb(225, 190, 110));
                    }
                    let response = ui.selectable_label(selected, text);
                    if selected && slot == position {
                        response.scroll_to_me(None);
                    }
                    if let Some(error) = &row.error {
                        response.on_hover_text(error);
                    } else {
                        let conflicts: Vec<String> = row
                            .confirmations()
                            .iter()
                            .filter(|found| found.is_conflict())
                            .map(|found| {
                                format!(
                                    "structure proves {}: {}",
                                    found.proves.singular(),
                                    found.evidence
                                )
                            })
                            .collect();
                        if !conflicts.is_empty() {
                            response.clone().on_hover_text(conflicts.join("\n"));
                        }
                        if response.clicked() {
                            clicked = Some(index);
                        }
                    }
                }
            });
        if let Some(index) = clicked {
            self.browser_focus = true;
            self.select_model(index);
        }
    }

    /// The running session, in the words the Profile page prints.
    ///
    /// `None` whenever no session is running, which is the page's fallback to
    /// the seed. The event label is the one the transport is playing and the
    /// moment is the executed tick the shown copy was sampled at.
    fn live_profile_view(&self) -> Option<crate::profile_tab::LiveView> {
        let (tick, _) = self.cutscenes.live_state()?;
        let status = self.cutscenes.runtime.as_ref()?.status();
        let playing = matches!(
            status.phase,
            crate::playback::PlaybackPhase::Playing | crate::playback::PlaybackPhase::Preparing
        );
        Some(crate::profile_tab::LiveView {
            event: self.cutscenes.playing_label(),
            tick,
            playing,
        })
    }

    fn map_browser(&mut self, ui: &mut Ui) {
        if self.maps.is_empty() {
            ui.weak(if self.source_path.is_some() {
                "Enumerating map archives…"
            } else {
                "Select a game folder or ISO in the header."
            });
            if self.source_path.is_some()
                && !self.service.busy()
                && ui.button("Enumerate map archives").clicked()
                && let Some(path) = self.source_path.clone()
            {
                self.maps_requested = true;
                self.start(Job::Maps { path });
            }
            return;
        }
        let query = self.search_text();
        let filtered: Vec<usize> = self
            .maps
            .iter()
            .enumerate()
            .filter(|(_, row)| row.matches(&query))
            .map(|(index, _)| index)
            .collect();
        let scanned = self.maps.iter().filter(|row| row.slots.is_some()).count();
        ui.weak(format!(
            "{} of {} archives · {scanned} scanned · map id = disk file − 206",
            filtered.len(),
            self.maps.len()
        ));
        self.map_scene_bar(ui);
        let current = self
            .map_selection
            .and_then(|selected| filtered.iter().position(|index| *index == selected))
            .unwrap_or(0);
        let (position, open) = Self::navigate(ui, self.browser_focus, current, filtered.len());
        if self.map_selection.is_none() {
            // Land on a row without loading it: keyboard focus starts here.
            self.map_selection = filtered.get(position).copied();
        } else if position != current
            && let Some(index) = filtered.get(position).copied()
        {
            self.select_map(index);
        }
        if open && let Some(index) = filtered.get(position).copied() {
            self.select_map(index);
        }
        let row_height = ui.text_style_height(&egui::TextStyle::Body) + 4.0;
        let mut clicked = None;
        egui::ScrollArea::vertical()
            .auto_shrink([false, false])
            .show_rows(ui, row_height, filtered.len(), |ui, range| {
                for slot in range {
                    let Some(index) = filtered.get(slot).copied() else {
                        continue;
                    };
                    let Some(row) = self.maps.get(index) else {
                        continue;
                    };
                    let selected = self.map_selection == Some(index);
                    let shown = self.map_view.requested() == Some(row.map);
                    let mut text =
                        egui::RichText::new(format!("{} · {}", row.category_label(), row.label()));
                    if shown {
                        text = text.strong();
                    }
                    let response = ui.selectable_label(selected, text);
                    if selected && slot == position {
                        response.scroll_to_me(None);
                    }
                    if let Some(error) = &row.error {
                        response.on_hover_text(error);
                    } else {
                        let response = response.on_hover_text(row.classification().evidence);
                        if response.clicked() {
                            clicked = Some(index);
                        }
                    }
                }
            });
        if let Some(index) = clicked {
            self.browser_focus = true;
            self.select_map(index);
        }
    }

    /// The shown map's preparation state, prepared counts and reduced-effects
    /// badge, directly above the listing. The badge is the shown map's own, not
    /// the Models workspace's.
    fn map_scene_bar(&mut self, ui: &mut Ui) {
        let effects = self.effects().len();
        match self.map_view.state() {
            LoadState::Idle => {
                ui.weak("No map is displayed. Select a row to prepare and render its scene.");
                return;
            }
            LoadState::Loading => {
                ui.horizontal_wrapped(|ui| {
                    ui.spinner();
                    ui.label(format!(
                        "Preparing map {}…",
                        self.map_view
                            .requested()
                            .map_or_else(String::new, |map| map.to_string())
                    ));
                    if ui.button("Cancel").clicked() {
                        self.service.cancel();
                        self.map_view.cancel();
                    }
                });
                return;
            }
            LoadState::Failed | LoadState::Cancelled => {
                ui.colored_label(
                    egui::Color32::from_rgb(220, 140, 120),
                    self.map_view.message().unwrap_or("map preparation stopped"),
                );
                return;
            }
            LoadState::Ready => {}
        }
        let Some(lines) = self.map_view.prepared().map(|prepared| {
            [
                format!("Showing map {} · {}", prepared.map, prepared.address),
                prepared.summary(),
                format!(
                    "receiver: {} · authored cameras: {} · schedules: {}",
                    if prepared.is_receiver() {
                        "terrain groups bound to scene objects"
                    } else {
                        "no terrain attachment, so no shadow-resolve insertion point"
                    },
                    prepared.cameras.len(),
                    prepared.schedules.len(),
                ),
            ]
        }) else {
            return;
        };
        ui.label(&lines[0]);
        ui.small(&lines[1]);
        ui.small(&lines[2]);
        if ui
            .button(format!("reduced effects: {effects}"))
            .on_hover_text("Effects this renderer does not produce for the shown map.")
            .clicked()
        {
            self.diagnostics = true;
        }
    }

    fn inspector(&mut self, ui: &mut Ui) {
        ui.horizontal(|ui| {
            ui.heading("Inspector");
            if ui.small_button("Hide").clicked()
                && let Some((_, state)) = self
                    .workspaces
                    .iter_mut()
                    .find(|(workspace, _)| *workspace == self.active)
            {
                state.inspector = false;
            }
        });
        ui.separator();
        egui::ScrollArea::vertical()
            .auto_shrink([false, false])
            .show(ui, |ui| {
                ui.weak(
                    "Names are not shown: the community label table's provenance is open, so only ids, addresses and structural facts appear here.",
                );
                match self.active {
                    Workspace::Models => self.model_inspector(ui),
                    Workspace::Maps => self.map_inspector(ui),
                    // The Cutscenes and Movies inspectors are the research
                    // read-outs -- actors, script counters, audio counters,
                    // timing, digests and the session-seed panel -- and are
                    // absent from a release binary. `show` never opens the
                    // panel for those workspaces there either; this `cfg` is
                    // what makes the code itself compile out.
                    #[cfg(any(debug_assertions, feature = "debug-ui"))]
                    Workspace::Cutscenes => self.cutscenes.inspector(ui),
                    #[cfg(any(debug_assertions, feature = "debug-ui"))]
                    Workspace::Movies => self.movies.inspector(ui, &mut self.cutscenes.settings),
                    workspace => {
                        ui.label(workspace.description());
                        ui.weak("No inspector sections for this workspace yet.");
                    }
                }
                ui.collapsing("Source", |ui| match &self.identity {
                    Some(identity) => {
                        ui.monospace(&identity.path);
                        ui.label(format!(
                            "build {} · {}",
                            identity.build, identity.product_code
                        ));
                        if let Some(namespace) = &identity.save_namespace {
                            ui.label(format!("save namespace {namespace}"));
                        }
                        for line in &identity.evidence {
                            ui.small(line);
                        }
                        ui.weak("Identity is read from the source's own evidence, never its name.");
                    }
                    None => {
                        ui.weak("No identified source.");
                    }
                });
            });
    }

    fn model_inspector(&mut self, ui: &mut Ui) {
        let row = self
            .model_selection
            .and_then(|index| self.models.get(index))
            .cloned();
        // The model viewer's own sections come first: they are what the
        // workspace is for.
        crate::model_view::inspector(&mut self.model_view, ui);
        ui.collapsing("Category", |ui| {
            let Some(row) = &row else {
                ui.weak("No package selected.");
                return;
            };
            ui.strong(row.name_label());
            match row.category_id() {
                Some(id) => ui.label(format!(
                    "id {id} inside {} · entity {} · disk {}",
                    row.category().label(),
                    row.entity,
                    row.disk
                )),
                None => ui.label(format!("no id inside {}", row.category().label())),
            };
            ui.small(row.classification.evidence);
            // The loaded package's own facts when it is this row, so a
            // selection is confirmed before the corpus scan reaches it.
            let loaded = self
                .model_detail
                .as_ref()
                .filter(|detail| detail.address == row.address);
            let facts = match loaded {
                Some(detail) => PackageFacts {
                    chara_attr_data: detail.face_data,
                    particle_emitters: detail.emitters,
                    named_by_item_table: row.named_by_item_table,
                },
                None => row.facts(),
            };
            let confirmations = lycoris_formats::catalog::confirm(&row.classification, &facts);
            if confirmations.is_empty() {
                ui.weak(if loaded.is_some() || row.structure.is_some() {
                    "No structural proof in this package: the file number is the only evidence."
                } else {
                    "Not scanned yet: the file number is the only evidence so far."
                });
            }
            for found in &confirmations {
                let line = format!(
                    "{} {} {}",
                    if found.agrees {
                        "confirmed"
                    } else if found.is_conflict() {
                        "CONFLICT —"
                    } else {
                        "also proves"
                    },
                    found.proves.singular(),
                    if found.agrees { "" } else { "structure" }
                );
                if found.is_conflict() {
                    ui.colored_label(egui::Color32::from_rgb(225, 190, 110), line);
                } else {
                    ui.label(line);
                }
                ui.small(found.evidence);
            }
            if let Some(attributes) = facts.chara_attr_data {
                ui.small(format!(
                    "character attributes: face morph {} · eye control {} · expressions {}",
                    attributes.face_morph,
                    attributes.eye_control,
                    attributes
                        .chrfm
                        .map_or_else(|| "none".to_owned(), |table| table.expressions.to_string())
                ));
            }
            if loaded.is_some() || row.structure.is_some() {
                ui.small(format!(
                    "LCTP particle emitters: {}",
                    facts.particle_emitters
                ));
            }
            ui.weak(
                "Categories come from the engine's own file-number formulas, never from a name or a community label table.",
            );
        });
        ui.collapsing("Selection", |ui| match &self.model_detail {
            Some(detail) => {
                ui.monospace(&detail.address);
                ui.label(format!("{} decoded bytes", detail.decoded_bytes));
                ui.label(format!("{} segments", detail.segments.len()));
            }
            None => {
                ui.weak("No package loaded.");
            }
        });
        if let Some(detail) = &self.model_detail {
            ui.collapsing("Structure", |ui| {
                ui.label(format!(
                    "FPS records {} ({} with strip counts)",
                    detail.fps_records, detail.fps_triangle_strips
                ));
                ui.label(format!(
                    "texture entries {} · FIS images {} · named {} · unsupported {}",
                    detail.texture_entries,
                    detail.fis_images,
                    detail.named_texture_references,
                    detail.unsupported_texture_references
                ));
                ui.label(format!("FSS nodes {}", detail.fss_nodes));
                if detail.modifier_nodes.is_empty() {
                    ui.weak("no physique/morph/reflect/rgba modifier nodes");
                } else {
                    for (name, count) in &detail.modifier_nodes {
                        ui.label(format!("modifier {name}: {count}"));
                    }
                }
                for physique in &detail.physique {
                    ui.label(format!(
                        "physique segment {}: {} blocks, {} bones, double buffered {}",
                        physique.segment, physique.blocks, physique.bones, physique.double_buffered
                    ));
                }
                match &detail.animation {
                    Some(animation) => ui.label(format!(
                        "FAS v{}: {} tracks, {} controllers, {} channels, {:.1} frames (last key {:.1})",
                        animation.version,
                        animation.tracks,
                        animation.controllers,
                        animation.channels,
                        animation.duration_frames,
                        animation.last_key_frame
                    )),
                    None => ui.weak("no HFAS animation segment in this package"),
                };
            });
            ui.collapsing("Segments", |ui| {
                for segment in &detail.segments {
                    ui.monospace(format!(
                        "{:>3} {:<5} +{:#08x} {} bytes",
                        segment.index, segment.tag, segment.offset, segment.bytes
                    ));
                }
            });
            if !detail.problems.is_empty() {
                ui.collapsing("Reader refusals", |ui| {
                    for problem in &detail.problems {
                        ui.small(problem);
                    }
                });
            }
        }
        ui.collapsing("Render options", |ui| {
            ui.weak("Every option below is pending in this inspection path.");
            for (name, reason) in PENDING_RENDER_OPTIONS {
                let mut off = false;
                ui.add_enabled(
                    false,
                    egui::Checkbox::new(&mut off, format!("{name} (pending)")),
                )
                .on_disabled_hover_text(reason);
            }
        });
        ui.collapsing("Camera", |ui| {
            let mut camera = self.camera;
            let mut changed = ui
                .add(egui::Slider::new(&mut camera.yaw, -180.0..=180.0).text("Orbit"))
                .changed();
            changed |= ui
                .add(egui::Slider::new(&mut camera.pitch, -89.0..=89.0).text("Elevation"))
                .changed();
            changed |= ui
                .add(
                    egui::Slider::new(&mut camera.zoom, 0.1..=8.0)
                        .logarithmic(true)
                        .text("Zoom"),
                )
                .changed();
            if ui.button("Reset view").clicked() {
                camera = Default::default();
                changed = true;
            }
            if changed {
                self.camera = camera;
                self.camera_dirty = true;
            }
            ui.weak("Orbit/elevation/zoom only; viewport panning is not implemented.");
        });
    }

    fn map_inspector(&mut self, ui: &mut Ui) {
        let Some(row) = self.map_selection.and_then(|index| self.maps.get(index)) else {
            ui.weak("No map selected.");
            return;
        };
        let (map, disk, bytes) = (row.map, row.disk, row.stored_bytes);
        let named: Vec<&'static str> = row.named_formats();
        let slots = row.slots.clone();
        let error = row.error.clone();
        ui.collapsing("Archive", |ui| {
            ui.label(format!("map {map} · disk file {disk} · {bytes} bytes"));
            ui.weak("map id = disk file − 206");
            for name in NAMED_MAP_FORMATS {
                ui.label(format!(
                    "{name}: {}",
                    if named.contains(&name) {
                        "present"
                    } else if slots.is_some() {
                        "absent"
                    } else {
                        "not scanned"
                    }
                ));
            }
            if let Some(error) = &error {
                ui.small(error);
            }
        });
        if let Some(slots) = &slots {
            ui.collapsing("Attachment slots", |ui| {
                for slot in slots {
                    ui.monospace(format!(
                        "slot {} · {} bytes · {}",
                        slot.slot,
                        slot.decoded_bytes,
                        if slot.formats.is_empty() {
                            "unrecognised".to_owned()
                        } else {
                            slot.formats.join(" ")
                        }
                    ));
                    if let Some(note) = &slot.note {
                        ui.small(note);
                    }
                }
            });
        }
        self.map_environment(ui);
        self.map_animation(ui);
        self.map_camera(ui);
        self.map_nodes(ui);
        self.map_scene_inspector(ui);
        ui.collapsing("Static volume preview", |ui| {
            ui.weak(
                "The explicit static integration the app already has: this map's slot 3 scene and slot 5 terrain, the model currently loaded in Models, and one FSS attachment chosen by hand. It is not event placement and not a runtime map render.",
            );
            ui.label(match &self.loaded_address {
                Some(address) => format!("model: {address}"),
                None => "model: none loaded".to_owned(),
            });
            ui.horizontal_wrapped(|ui| {
                ui.label("FSS tree segment");
                ui.add(egui::TextEdit::singleline(&mut self.volume_tree).desired_width(48.0));
                ui.label("node");
                ui.add(egui::TextEdit::singleline(&mut self.volume_node).desired_width(48.0));
            });
            if ui.button("Prepare and submit").clicked() {
                self.request_volume_preview();
            }
        });
    }

    /// The environmental controls. Every one changes the prepared scene or the
    /// pixel stage; when no map is prepared they are disabled with the reason
    /// rather than shown as if they worked.
    fn map_environment(&mut self, ui: &mut Ui) {
        ui.collapsing("Environment", |ui| {
            let ready = self.map_view.state() == LoadState::Ready;
            let reason = "No prepared map: select one in the browser.";
            let mut controls = self.map_view.controls;
            let mut changed = false;

            ui.label("Time of day (world clock)");
            let mut minutes = self.map_view.clock_minutes();
            let label = map_workspace::clock_text(minutes);
            ui.horizontal_wrapped(|ui| {
                if ui
                    .add_enabled(
                        ready,
                        egui::Slider::new(&mut minutes, 0..=map_workspace::DAY_MINUTES - 1)
                            .text(label),
                    )
                    .on_disabled_hover_text(reason)
                    .changed()
                {
                    controls.day_frame = map_workspace::day_frame_of_clock(minutes);
                    changed = true;
                }
                for (label, at) in [("06:00", 6 * 60), ("13:00", 13 * 60), ("20:00", 20 * 60)] {
                    if ui.add_enabled(ready, egui::Button::new(label).small()).clicked() {
                        controls.day_frame = map_workspace::day_frame_of_clock(at);
                        changed = true;
                    }
                }
            });
            ui.small(format!(
                "day frame {:.5} of 120; world clock {} ticks",
                controls.day_frame,
                map_workspace::clock_ticks(minutes)
            ));
            match self.map_view.prepared() {
                Some(prepared) if prepared.schedules.is_empty() => {
                    ui.small("This map has no world-clock schedule; the frame still selects the ambient band.");
                }
                Some(prepared) => {
                    for schedule in &prepared.schedules {
                        ui.small(format!(
                            "script {}: {} bands · {}",
                            schedule.script,
                            schedule.bands.len(),
                            schedule.selected_label()
                        ));
                    }
                }
                None => {}
            }
            ui.separator();
            ui.label("Terrain group selection");
            for kind in [
                map_view::GROUP_NORMAL,
                map_view::GROUP_EVENT,
                map_view::GROUP_CAMERA,
                map_view::GROUP_ZONE,
            ] {
                let mut on = controls.groups.selects(kind);
                if ui
                    .add_enabled(ready, egui::Checkbox::new(&mut on, kind.name()))
                    .on_disabled_hover_text(reason)
                    .changed()
                {
                    controls.groups = map_view::toggle_group(controls.groups, kind, on);
                    changed = true;
                }
            }
            ui.small(
                "Selection never reorders and never drops a group: an unselected kind is still reported with selected = false. The RLF2 landscape is collision and height data, not drawn geometry, so this changes the terrain rows and the receiver facts rather than the picture.",
            );
            ui.separator();
            ui.label("Script visibility");
            // Selectable: the resolved hide list is carried into
            // `ScenePackage::hidden_nodes`, so the policy changes the picture
            // as well as the counts.
            for (policy, label) in map_view::SCRIPT_VISIBILITY_CHOICES {
                let on = controls.script_visibility == policy;
                if ui
                    .selectable_label(on, label)
                    .on_hover_text(
                        "map_scene::prepare resolves the slot-2 entry script's background visibility hides and ScenePass::build_scene skips those nodes at submission, which is where the engine's take effect. Ignore is the authored-visibility configuration render_baseline.json was frozen under.",
                    )
                    .clicked()
                    && !on
                {
                    controls.script_visibility = policy;
                    changed = true;
                }
            }
            ui.small(
                "An inspection output, not evaluated script: the union of every mode-1 0x47 call in file order. Mode-2 calls need interpreter state and are skipped.",
            );
            ui.separator();
            ui.label("Background colour (RS_BACKGROUND)");
            ui.horizontal_wrapped(|ui| {
                for (index, channel) in ["R", "G", "B"].into_iter().enumerate() {
                    let mut value = controls.background.rgb[index];
                    if ui
                        .add(egui::DragValue::new(&mut value).prefix(format!("{channel} ")))
                        .changed()
                    {
                        controls.background.rgb[index] = value;
                        changed = true;
                    }
                }
                if ui.button("D004").clicked() {
                    controls.background.rgb = lycoris_render::map_scene::D004_BACKGROUND;
                    changed = true;
                }
            });
            ui.small("A clear colour, not a group selector: it selects no geometry.");
            ui.separator();
            ui.label("Display aspect");
            // The orbit is orthographic and has no display aspect at all, so
            // the control is disabled under it rather than shown as if it did
            // something.
            let aspect_applies = self.map_view.preset() != &CameraPreset::Orbit;
            for (mode, label) in map_view::DISPLAY_CHOICES {
                let response = ui.add_enabled(
                    aspect_applies,
                    egui::RadioButton::new(controls.display == mode, label),
                );
                if aspect_applies {
                    if response
                        .on_hover_text(
                            "Letterboxing restricts the viewport; the projection is never scaled to fill a wider widget.",
                        )
                        .clicked()
                    {
                        controls.display = mode;
                        changed = true;
                    }
                } else {
                    response.on_disabled_hover_text(
                        "The inspection orbit is orthographic and has no display aspect. Choose a game camera — free fly, an authored camera or a console frame — for 4:3/16:9 to change the picture.",
                    );
                }
            }
            if changed && self.map_view.apply_controls(controls) {
                self.restart_map_scene();
            }
        });
    }

    fn map_animation(&mut self, ui: &mut Ui) {
        ui.collapsing("Map animation", |ui| {
            if self.map_view.state() != LoadState::Ready {
                ui.weak("No prepared map: select one in the browser.");
                return;
            }
            let settle = self.map_view.animation.settle_ticks();
            let mut ticks = self.map_view.animation.ticks;
            let mut playing = self.map_view.animation.playing;
            let mut moved = false;
            // At least ten seconds of Runs, at least the settled tick and at
            // least where the slider already stands, and never past the replay
            // bound.
            let ceiling = settle
                .max(ticks)
                .clamp(600, map_workspace::MAX_REPLAY_TICKS);
            moved |= ui
                .add(egui::Slider::new(&mut ticks, 0..=ceiling).text("Runs since map entry"))
                .on_hover_text(
                    "The number of animation updates since map entry. At the default clock rate and speed 1.0 this matches the animation counter saved in the game state.",
                )
                .changed();
            ui.horizontal_wrapped(|ui| {
                if ui.selectable_label(playing, "Play").clicked() {
                    playing = !playing;
                }
                if ui.button("Entry (0)").clicked() {
                    ticks = 0;
                    moved = true;
                }
                if ui.button(format!("Settled ({settle})")).clicked() {
                    ticks = settle;
                    moved = true;
                }
                if ui.small_button("+1").clicked() {
                    ticks = ticks.saturating_add(1);
                    moved = true;
                }
                if ui.small_button("+60").clicked() {
                    ticks = ticks.saturating_add(60);
                    moved = true;
                }
            });
            ui.small(
                "Play updates the map pose every frame. Scrub to inspect a single frame.",
            );
            self.map_view.animation.playing = playing;
            if moved {
                self.map_view.animation.ticks = ticks;
                self.map_view.apply_animation();
            }
            ui.small(format!(
                "counter {} - evaluated frame {} - {} live play record(s)",
                self.map_view.animation.counter(),
                match self.map_view.animation.evaluated_frame() {
                    Some(frame) => format!("{frame}"),
                    None => "none: no Run yet, so every node keeps scene-tree construction's authored channel"
                        .to_owned(),
                },
                self.map_view.animation.frames().len(),
            ));
            let plays: Vec<String> = self
                .map_view
                .animation
                .plays()
                .iter()
                .map(|play| {
                    format!(
                        "{} - {:?} - {}..{} speed {} loops {:#06x} flags {:#06x} @ {:#x}",
                        play.name_text(),
                        play.source,
                        play.start,
                        play.end,
                        play.speed,
                        play.loops,
                        play.flags,
                        play.offset
                    )
                })
                .collect();
            if plays.is_empty() {
                ui.small(
                    "This map's own script 0 issues no map-animation command on the unconditional path and the selected world-clock band has none either.",
                );
            } else {
                ui.collapsing(format!("map-animation command plays: {}", plays.len()), |ui| {
                    for row in &plays {
                        ui.monospace(row);
                    }
                    ui.weak(
                        "Read from the map's own mode-3 script 0 (map setup) and replayed through the engine's own map animation table table. Conditions are not evaluated: this is the union in file order, following only unconditional jumps, the same reading map_scene takes for the 0x47 hides.",
                    );
                });
            }
            let frames: Vec<String> = self
                .map_view
                .animation
                .frames()
                .iter()
                .map(|frame| {
                    let end = frame.name.iter().position(|byte| *byte == 0).unwrap_or(16);
                    format!(
                        "node {} {} @ {}",
                        frame.node,
                        String::from_utf8_lossy(&frame.name[..end]),
                        frame.frame
                    )
                })
                .collect();
            if !frames.is_empty() {
                ui.collapsing(format!("Live play records: {}", frames.len()), |ui| {
                    for row in &frames {
                        ui.monospace(row);
                    }
                });
            }
            for note in self.map_view.animation.notes() {
                ui.small(note);
            }
        });
    }

    /// The map's node tree: every scene node with what it is, what moves it,
    /// why it is hidden, and a tick box that hides it here.
    fn map_nodes(&mut self, ui: &mut Ui) {
        ui.collapsing("Nodes", |ui| {
            if self.map_view.state() != LoadState::Ready {
                ui.weak("No prepared map: select one in the browser.");
                return;
            }
            if self.map_view.nodes.is_empty() {
                ui.weak("This map's slot-3 chain placed no node with a runtime record.");
                return;
            }
            ui.horizontal_wrapped(|ui| {
                if ui.button("Show all").clicked() {
                    self.map_view.nodes.show_all();
                    self.map_view.invalidate_scene();
                }
                if ui.button("Invert").clicked() {
                    self.map_view.nodes.invert();
                    self.map_view.invalidate_scene();
                }
                ui.label(format!(
                    "{} node(s), {} hidden here, {} culled by the facing gate",
                    self.map_view.nodes.rows().len(),
                    self.map_view.nodes.operator_hidden_nodes().len(),
                    self.map_view.facing_hidden().len(),
                ));
            });
            for refusal in self.map_view.facing_refusals() {
                ui.small(refusal);
            }
            ui.small(
                "Untick to hide a node and everything beneath it, the way the legacy viewer's tree does. An engine hide - the entry script's visibility command, the authored FSS visibility, the selected zone, or view-frustum culling's facing gate - is shown as a reason and applies whether or not the box is ticked.",
            );
            let tree = &self.map_view.nodes;
            let rows: Vec<(usize, u32, String, String, bool, bool)> = tree
                .rows()
                .iter()
                .map(|row| {
                    (
                        row.tree_index,
                        row.node_index,
                        row.label(),
                        row.detail(),
                        tree.operator_hidden(row.tree_index, row.node_index),
                        row.hidden.any(),
                    )
                })
                .collect();
            let mut toggled = None;
            let mut isolated = None;
            let height = ui.text_style_height(&egui::TextStyle::Body) + 6.0;
            egui::ScrollArea::vertical()
                .max_height(420.0)
                .auto_shrink([false, false])
                .show_rows(ui, height, rows.len(), |ui, range| {
                    for slot in range {
                        let Some((tree, node, label, detail, operator, hidden)) = rows.get(slot)
                        else {
                            continue;
                        };
                        ui.horizontal(|ui| {
                            let mut visible = !*operator;
                            if ui.checkbox(&mut visible, "").changed() {
                                toggled = Some((*tree, *node, visible));
                            }
                            let mut text = egui::RichText::new(format!("{tree}/{node} {label}"));
                            if *hidden {
                                text = text.weak();
                            }
                            if ui
                                .selectable_label(false, text)
                                .on_hover_text(detail)
                                .clicked()
                            {
                                isolated = Some((*tree, *node));
                            }
                        });
                    }
                });
            ui.small("Click a name to isolate its subtree.");
            if let Some((tree, node, visible)) = toggled {
                self.map_view.nodes.set_visible(tree, node, visible);
                self.map_view.invalidate_scene();
            } else if let Some((tree, node)) = isolated {
                self.map_view.nodes.isolate(tree, node);
                self.map_view.invalidate_scene();
            }
            for note in self.map_view.nodes.notes() {
                ui.small(note);
            }
        });
    }

    /// Camera presets: the orbit, the free-fly camera, the map's own authored
    /// cameras and the console-frame presets recorded on this map.
    fn map_camera(&mut self, ui: &mut Ui) {
        ui.collapsing("Camera", |ui| {
            let current = self.map_view.preset().clone();
            let mut chosen: Option<CameraPreset> = None;
            for entry in self.map_view.presets() {
                let selected = entry.preset == current;
                let response = ui.add_enabled(
                    entry.enabled,
                    egui::RadioButton::new(selected, entry.label.clone()),
                );
                if !entry.enabled {
                    response.on_disabled_hover_text(entry.reason);
                } else if response.clicked() {
                    chosen = Some(entry.preset);
                }
            }
            if let Some(preset) = chosen
                && let Err(error) = self.map_view.set_preset(preset)
            {
                self.report_failure(error);
            }
            for refusal in self.map_view.console_refusals() {
                ui.small(refusal);
            }
            ui.separator();
            match self.map_view.preset().clone() {
                CameraPreset::Entry => {

                    ui.small(
                        "Stand position 1 and the map's own rail camera node. Choose Orbit or Free fly to move; the entry pose is the archive's, not the viewer's.",
                    );
                    if let Some(prepared) = self.map_view.prepared() {
                        match crate::map_workspace::stand_positions(
                            prepared.terrain_data.as_deref(),
                            255,
                        ) {
                            Ok(stands) => {
                                let usable = stands.iter().filter(|stand| !stand.empty).count();
                                ui.small(format!(
                                    "RLF2 stand table: {} record(s), {usable} usable; stand-position lookup ",
                                    stands.len()
                                ));
                            }
                            Err(error) => {
                                ui.small(format!("RLF2 stand table refused: {error}"));
                            }
                        }
                    }
                }
                CameraPreset::Orbit => {
                    let mut camera = self.camera;
                    let mut changed = ui
                        .add(egui::Slider::new(&mut camera.yaw, -180.0..=180.0).text("Orbit"))
                        .changed();
                    changed |= ui
                        .add(egui::Slider::new(&mut camera.pitch, -89.0..=89.0).text("Elevation"))
                        .changed();
                    changed |= ui
                        .add(
                            egui::Slider::new(&mut camera.zoom, 0.1..=8.0)
                                .logarithmic(true)
                                .text("Zoom"),
                        )
                        .changed();
                    if ui.button("Reset view").clicked() {
                        camera = Default::default();
                        changed = true;
                    }
                    if changed {
                        self.camera = camera;
                        self.map_view.orbit = camera;
                        self.map_view.touch_camera();
                    }
                    ui.small(
                        "Orthographic, fitted to the map's own bounds. Viewport panning is not implemented.",
                    );
                }
                CameraPreset::FreeFly => {
                    let mut fly = self.map_view.free_fly;
                    let mut changed = false;
                    for (index, axis) in ["X", "Y (down)", "Z"].into_iter().enumerate() {
                        changed |= ui
                            .add(
                                egui::DragValue::new(&mut fly.position[index])
                                    .prefix(format!("{axis} ")),
                            )
                            .changed();
                    }
                    changed |= ui
                        .add(egui::Slider::new(&mut fly.yaw, -180.0..=180.0).text("Yaw"))
                        .changed();
                    changed |= ui
                        .add(egui::Slider::new(&mut fly.pitch, -89.0..=89.0).text("Pitch"))
                        .changed();
                    changed |= ui
                        .add(
                            egui::Slider::new(&mut fly.speed, 1.0..=5000.0)
                                .logarithmic(true)
                                .text("Step"),
                        )
                        .changed();
                    if ui.button("Reset free-fly").clicked() {
                        fly = Default::default();
                        changed = true;
                    }
                    if changed {
                        self.map_view.free_fly = fly;
                        self.map_view.touch_camera();
                    }
                    ui.small(
                        "The engine's Y-down basis through the game camera: background camera defaults on a 640x448 basis, the automatic near-plane rule, clip matrix.",
                    );
                }
                CameraPreset::Authored(index) => {
                    if let Some(camera) = self
                        .map_view
                        .prepared()
                        .and_then(|prepared| prepared.cameras.get(index))
                    {
                        ui.small(format!(
                            "tree segment {} node {} · target {:?} · fov {} · near {} far {}",
                            camera.tree_segment,
                            camera.node_index,
                            camera.target_node,
                            camera.projection.angle_260,
                            camera.projection.viewport_290[2],
                            camera.projection.viewport_2a0[2],
                        ));
                    }
                    ui.small(
                        "The map's own FSS camera record, evaluated at its stored pose with a target transform when it names a target. Rail camera and the per-frame controllers are M4.",
                    );
                }
                CameraPreset::Console(stem) => {
                    if let Some(camera) = self
                        .map_view
                        .console_for(self.map_view.prepared().map_or(0, |map| map.map))
                        .into_iter()
                        .find(|camera| camera.stem == stem)
                    {
                        ui.small(format!(
                            "live projection scale {} · aspect {} · zoom {} · near rule {}",
                            camera.stored_scale_x,
                            camera.projection.ratio_27c,
                            camera.projection.scale_258,
                            if camera.projection.flag_3dd == 0 {
                                "authored near plane"
                            } else {
                                "auto, sx/16"
                            },
                        ));
                        match camera.scale_deviation() {
                            Ok(deviation) => ui.small(format!(
                                "this port recomputes projection scale within {deviation} of the console's"
                            )),
                            Err(error) => ui.small(format!("scale check refused: {error}")),
                        };
                    }
                    ui.small(
                        "The live camera a PCSX2 savestate froze, read by lycoris savestate-camera. Its zoom and aspect ratio are already post-zoom, so the widescreen zoom is not applied a second time.",
                    );
                }
            }
        });
    }

    /// What `map_scene::prepare` produced for the shown map.
    fn map_scene_inspector(&mut self, ui: &mut Ui) {
        let Some(prepared) = self.map_view.prepared() else {
            return;
        };
        ui.collapsing("Placements", |ui| {
            for placement in &prepared.placements {
                ui.monospace(format!(
                    "{:>3} tree {:>2} seg {:>3} {:>4} items {:>3} nodes {} hidden {} lights{}",
                    placement.model_index,
                    placement.tree_index,
                    placement.segment_index,
                    placement.items,
                    placement.nodes,
                    placement.hidden_at_spawn + placement.hidden_by_script,
                    placement.lights,
                    if placement.receiver { " receiver" } else { "" },
                ));
            }
            ui.small(
                "The leading number is the placement's own model_index, the paint-order tie-break map-scene.md step 2 assigns. The GPU draws the chain as one package, so that ordinal is reported here rather than applied.",
            );
        });
        ui.collapsing(
            format!("Terrain ({} groups)", prepared.terrain.len()),
            |ui| {
                for group in &prepared.terrain {
                    ui.monospace(format!(
                        "{:>3} {:<7} id {:>3} {:>6} tri {}{}{}",
                        group.group,
                        group
                            .kind
                            .map_or("unknown", lycoris_render::map_scene::GroupKind::name),
                        group.id,
                        group.triangles,
                        if group.selected {
                            "selected"
                        } else {
                            "unselected"
                        },
                        if group.disabled {
                            " authored-disabled"
                        } else {
                            ""
                        },
                        match (&group.attached_tree, &group.attached_name) {
                            (Some(tree), Some(name)) => format!(" → tree {tree} {name}"),
                            (Some(tree), None) => format!(" → tree {tree} (unnamed node)"),
                            _ => String::new(),
                        },
                    ));
                }
                ui.small(if prepared.terrain_present {
                "Slot 5 is present; groups stay in RLF2 directory order and an unselected one is still reported."
            } else {
                "This archive has no slot 5, so it binds no terrain and is not a shadow receiver."
            });
            },
        );
        ui.collapsing(
            format!("Authored lights ({})", prepared.lights.len()),
            |ui| {
                for light in &prepared.lights {
                    ui.monospace(format!(
                        "tree {} node {:>3} {}{}",
                        light.tree_index,
                        light.node_index,
                        light.name.as_deref().unwrap_or("unnamed"),
                        if light.caster { " caster" } else { "" },
                    ));
                }
                match &prepared.ambient {
                    Some(ambient) => ui.small(ambient.summary()),
                    None => ui.small(
                        "No ambient decoded: the light manager keeps its constructed quadword.",
                    ),
                };
            },
        );
        if !prepared.unsupported.is_empty() {
            ui.collapsing("Unsupported", |ui| {
                for row in &prepared.unsupported {
                    ui.small(row);
                }
            });
        }
    }

    fn transport(&mut self, ui: &mut Ui, narrow: bool) {
        if self.active == Workspace::Cutscenes {
            // The Cutscenes workspace owns a real transport: play, pause, stop,
            // restart, tick stepping and a cancellable seek. It is drawn here
            // so it stays directly below the viewing area, as plan section 4
            // places it.
            self.cutscenes.transport(ui);
            if self.movies.script_movie_active() && ui.button("Skip movie").clicked() {
                self.cutscenes.skip_movie();
                self.movies.skip_script_movie();
            }
            if DEBUG_UI
                && let Some((_, state)) = self
                    .workspaces
                    .iter_mut()
                    .find(|(workspace, _)| *workspace == self.active)
                && !state.inspector
                && !narrow
            {
                ui.toggle_value(&mut state.inspector, "Show inspector");
            }
            return;
        }
        if self.active == Workspace::Movies {
            self.movies.transport(ui, &self.cutscenes.settings);
            if DEBUG_UI
                && let Some((_, state)) = self
                    .workspaces
                    .iter_mut()
                    .find(|(workspace, _)| *workspace == self.active)
                && !state.inspector
                && !narrow
            {
                ui.toggle_value(&mut state.inspector, "Show inspector");
            }
            return;
        }
        if self.active == Workspace::Models && self.model_view.loaded.is_some() {
            crate::model_view::transport(&mut self.model_view, ui);
            if let Some((_, state)) = self
                .workspaces
                .iter_mut()
                .find(|(workspace, _)| *workspace == self.active)
                && !state.inspector
                && !narrow
            {
                ui.toggle_value(&mut state.inspector, "Show inspector");
            }
            return;
        }
        ui.horizontal_wrapped(|ui| {
            ui.weak("No active session · playback transport is pending (M3)");
            for control in ["Play", "Frame step", "Frame slider", "Lock in place"] {
                let mut off = false;
                ui.add_enabled(
                    false,
                    egui::Checkbox::new(&mut off, format!("{control} (pending)")),
                );
            }
            let Some((_, state)) = self
                .workspaces
                .iter_mut()
                .find(|(workspace, _)| *workspace == self.active)
            else {
                return;
            };
            if !state.inspector && !narrow {
                ui.toggle_value(&mut state.inspector, "Show inspector");
            }
            if narrow {
                ui.weak("Browser and inspector collapsed for this window size");
            }
        });
    }

    /// The reduced-effects list, the failures and the notices. Research
    /// tooling: a release build has no drawer and no badge that opens it.
    #[cfg(any(debug_assertions, feature = "debug-ui"))]
    fn diagnostics_drawer(&mut self, root: &mut Ui) {
        Panel::bottom("diagnostics").show(root, |ui| {
            let effects = self.effects();
            ui.horizontal_wrapped(|ui| {
                ui.toggle_value(&mut self.diagnostics, "Diagnostics");
                ui.weak(self.graphics_summary());
                ui.weak(format!("· reduced effects: {}", effects.len()));
            });
            if !self.diagnostics {
                return;
            }
            egui::ScrollArea::vertical()
                .max_height(220.0)
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    ui.collapsing(format!("Reduced effects ({})", effects.len()), |ui| {
                        ui.label(
                            "Everything this renderer does not produce for the shown scene. This list is never empty while a scene is displayed.",
                        );
                        for entry in &effects {
                            ui.horizontal_wrapped(|ui| {
                                ui.monospace(entry.code);
                                ui.strong(&entry.summary);
                            });
                            ui.small(&entry.detail);
                        }
                        ui.separator();
                        ui.small("Machine-readable report:");
                        let mut json = self.effects_json();
                        ui.add(
                            egui::TextEdit::multiline(&mut json)
                                .code_editor()
                                .desired_rows(4)
                                .desired_width(f32::INFINITY),
                        );
                    });
                    if !self.failures.is_empty() {
                        ui.collapsing(format!("Failures ({})", self.failures.len()), |ui| {
                            for failure in &self.failures {
                                ui.small(failure);
                            }
                        });
                    }
                    ui.collapsing("Notices", |ui| {
                        ui.small(&self.recent.status);
                        for note in &self.notes {
                            ui.small(note);
                        }
                        ui.small(
                            "Legacy 501/1 tick 1636 mismatch and 757/2 pacing defects remain open.",
                        );
                    });
                });
        });
    }

    fn central(&mut self, ui: &mut Ui) {
        if self.active == Workspace::Models {
            let preview = self
                .preview
                .as_ref()
                .map(|(id, label)| (*id, label.as_str()));
            // The Models viewing area is the model viewer's: orbit, pan, zoom
            // and the posed picture. `viewport::show` stays for the case where
            // no model view owns the scene.
            let changed = if self.model_view.loaded.is_some() {
                crate::model_view::central(&mut self.model_view, &mut self.camera, ui, preview)
            } else {
                viewport::show(ui, &mut self.camera, preview)
            };
            if changed {
                self.camera_dirty = true;
            }
            if self.model_view.transport.running && self.model_view.loaded.is_some() {
                ui.ctx().request_repaint();
            }
            return;
        }
        if self.active == Workspace::Maps {
            let preview = self
                .map_preview
                .as_ref()
                .map(|(id, label)| (*id, label.as_str()));
            map_view::show(ui, &mut self.map_view, preview);
            return;
        }
        if self.active == Workspace::Cutscenes {
            if self.movies.script_movie_active() && self.movies.texture().is_some() {
                let mode = movie_view_mode(
                    self.active,
                    (self.cutscenes.presenter.display, self.cutscenes.fullscreen),
                    (self.movies.display_mode(), self.movies.fullscreen),
                );
                self.movies.central(ui, mode);
            } else {
                self.cutscenes.central(ui);
            }
            return;
        }
        if self.active == Workspace::Movies {
            let mode = movie_view_mode(
                self.active,
                (self.cutscenes.presenter.display, self.cutscenes.fullscreen),
                (self.movies.display_mode(), self.movies.fullscreen),
            );
            self.movies.central(ui, mode);
            return;
        }
        if self.active == Workspace::Profile {
            // The reference the page shows beside each value. While an event
            // is playing it is that session's **own** running copy — the state
            // its scripts are mutating, republished by the simulation worker —
            // and otherwise the initialized session seed, which is what the
            // next Play would start from.
            let presets = self.cutscenes.profiles.presets();
            let live = self.live_profile_view();
            let live_state = self.cutscenes.live_state().map(|(_, state)| state);
            self.profile_tab.live = live;
            let base = live_state
                .as_deref()
                .or_else(|| self.cutscenes.profiles.profile_ready());
            crate::profile_tab::central(&mut self.profile_tab, ui, &presets, base);
            return;
        }
        ui.add_space(36.0);
        ui.heading(self.active.label());
        ui.label(self.active.description());
        ui.add_space(18.0);
        ui.label(
            "The Rust foundation is ready. Asset viewing and playback are still being migrated.",
        );
        if self.active == Workspace::Tools {
            ui.add_space(12.0);
            ui.label("Available now in the Rust CLI:");
            ui.monospace("lycoris source-list --game-path <extracted-folder>");
            ui.monospace("lycoris model-package-check --game-path <extracted-folder>");
            ui.monospace("lycoris status");
        }
    }
}

#[cfg(test)]
#[path = "../tests/unit/shell/tests.rs"]
mod tests;
