use crate::{
    catalog,
    effects_report::{SceneFacts, SceneKind},
    geometry_view::{Camera, CaptureTarget, GeometryView},
    scene_pass::{SceneOptions, ScenePackage},
};
use egui_wgpu::wgpu;
use lycoris_assets::{
    camera::{CameraFogCullingFields, CameraProjectionState},
    map_archive::PreparedMapArchive,
    skin::MatrixRows,
    transform::{NodeMatrices, ScaleFlagMode},
};
use lycoris_formats::{chain, ssf};
use lycoris_render::{
    ambient::{AmbientSeed, AmbientSource, DayWriter, MapAmbient},
    map_scene::{
        self, BackgroundColour, DaySchedule, GroupKind, GroupSelection, MapSceneOptions,
        ScriptVisibility,
    },
    view::{self, DisplayMode, GameCamera, ScreenPlacement},
};
use std::{
    io,
    path::{Path, PathBuf},
};

/// No console camera reports are loaded unless a directory is supplied.
pub const DEFAULT_CONSOLE_FRAMES: &str = "";

/// The archive slot the day-clock ambient animation lives in
/// (`main.rs`'s `--day-frame` path reads the same one).
const ANIMATION_SLOT: usize = 4;

/// The map scene's node/segment budget, the value every other map reader here
/// already uses.
const NODE_LIMIT: usize = 65536;

/// The `model_index` a background map is drawn at. See [`map_package`].
pub const MAP_MODEL_INDEX: u32 = 0;

fn other(message: impl ToString) -> io::Error {
    io::Error::other(message.to_string())
}

const IDENTITY: MatrixRows = [
    [1., 0., 0., 0.],
    [0., 1., 0., 0.],
    [0., 0., 1., 0.],
    [0., 0., 0., 1.],
];

// ------------------------------------------------------------------ controls

/// The environmental controls the inspector exposes. Some fields select the
/// immutable scene [`prepare`] builds and the others select the live picture
/// drawn from it; nothing here is decorative.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct EnvironmentControls {
    /// `0..120` world-clock day frame. Selects the schedule band and, through
    /// `lycoris_render::ambient`, the manager ambient.
    pub day_frame: f64,
    /// Immutable per-picture native frames. Viewer clock controls leave this None.
    pub environment_phases: Option<lycoris_engine::world::background_global::EnvironmentPhases>,
    /// Which `RLF2` group kinds this build contributes.
    pub groups: GroupSelection,
    /// Which slot-2 script supplies the spawn visibility overrides.
    pub script_visibility: ScriptVisibility,
    /// The viewer backdrop `RS_BACKGROUND` names; the colour pass clears to it.
    pub background: BackgroundColour,
    /// 4:3 or 16:9, which drives `apply_system_zoom` and the letterbox.
    pub display: DisplayMode,
}

impl Default for EnvironmentControls {
    fn default() -> Self {
        Self {
            day_frame: lycoris_render::ambient::DEFAULT_DAY_FRAME,
            environment_phases: None,
            groups: GroupSelection::all(),
            script_visibility: ScriptVisibility::default(),
            background: BackgroundColour::default(),
            display: DisplayMode::FourThree,
        }
    }
}

impl EnvironmentControls {
    /// The `map_scene` options these controls name. Zone stays 0: see the
    /// module documentation.
    #[must_use]
    pub fn scene_options(&self) -> MapSceneOptions {
        MapSceneOptions {
            zone: 0,
            model_index_base: 0,
            background: self.background,
            groups: self.groups,
            day_frame: self.day_frame,
            script_visibility: self.script_visibility,
            ..MapSceneOptions::default()
        }
    }

    #[must_use]
    pub fn revision(&self) -> u64 {
        const OFFSET: u64 = 0xcbf2_9ce4_8422_2325;
        const PRIME: u64 = 0x0000_0100_0000_01b3;
        let mut hash = OFFSET;
        let mut fold = |value: u64| {
            for byte in value.to_le_bytes() {
                hash ^= u64::from(byte);
                hash = hash.wrapping_mul(PRIME);
            }
        };
        for kind in [GROUP_NORMAL, GROUP_EVENT, GROUP_CAMERA, GROUP_ZONE] {
            fold(u64::from(self.groups.selects(kind)));
        }
        match self.script_visibility {
            ScriptVisibility::Ignore => fold(0),
            ScriptVisibility::EntryScript => fold(1),
            ScriptVisibility::Script(script) => {
                fold(2);
                fold(script as u64);
            }
        }
        hash
    }
    /// True when a control changes which records exist, so the scene has to be
    /// prepared again rather than only re-rendered.
    #[must_use]
    pub fn requires_preparation(&self, other: &Self) -> bool {
        self.groups != other.groups || self.script_visibility != other.script_visibility
    }
}

// ------------------------------------------------------------------- cameras

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FreeFly {
    pub position: [f32; 3],
    /// Degrees about the world down axis.
    pub yaw: f32,
    /// Degrees about the camera's own right axis; positive looks down.
    pub pitch: f32,
    /// World units per keypress step.
    pub speed: f32,
}

impl Default for FreeFly {
    fn default() -> Self {
        Self {
            position: [0.; 3],
            yaw: 0.,
            pitch: 0.,
            speed: 200.,
        }
    }
}

impl FreeFly {
    /// The camera's own axes as world vectors: `[right, down, forward]`.
    #[must_use]
    pub fn basis(&self) -> [[f32; 3]; 3] {
        let (sy, cy) = self.yaw.to_radians().sin_cos();
        let (sp, cp) = self.pitch.to_radians().sin_cos();
        [
            [cy, 0., -sy],
            [-sp * sy, cp, -sp * cy],
            [sy * cp, sp, cy * cp],
        ]
    }
    /// The camera world matrix, columns `X = right`, `Y = down`, `Z = forward`.
    pub fn world(&self) -> io::Result<MatrixRows> {
        let basis = self.basis();
        let mut world = IDENTITY;
        for row in 0..3 {
            for (column, axis) in basis.iter().enumerate() {
                world[row][column] = axis[row];
            }
            world[row][3] = self.position[row];
        }
        if !world.iter().flatten().all(|value| value.is_finite()) {
            return Err(other("free-fly camera matrix overflow"));
        }
        Ok(world)
    }
    /// Move along the camera's own axes: `(right, down, forward)` in steps.
    pub fn step(&mut self, along: [f32; 3]) {
        let basis = self.basis();
        let speed = self.speed;
        for (component, position) in self.position.iter_mut().enumerate() {
            let delta: f32 = basis
                .iter()
                .zip(along)
                .map(|(axis, amount)| axis[component] * amount)
                .sum();
            *position += delta * speed;
        }
    }
    /// Place the camera one scene extent back from `centre`, looking at it.
    pub fn frame(&mut self, centre: [f32; 3], extent: f32) {
        self.yaw = 0.;
        self.pitch = 0.;
        self.speed = (extent / 8.).max(1.);
        self.position = [centre[0], centre[1], centre[2] - extent * 2.5];
    }
}

/// One authored `FSS` camera of the map's slot-3 chain, already evaluated.
#[derive(Debug, Clone)]
pub struct AuthoredCamera {
    /// Position in the map's own camera list, which is the preset id.
    pub index: usize,
    /// The chain segment holding the tree this camera belongs to.
    pub tree_segment: usize,
    pub node_index: usize,
    /// The stored `FSS` node name, when the tree is a named one.
    pub name: Option<String>,
    /// The camera's own projection state before `apply_system_zoom`.
    pub projection: CameraProjectionState,

    pub world: MatrixRows,
    pub target_node: Option<usize>,
}

impl AuthoredCamera {
    #[must_use]
    pub fn label(&self) -> String {
        match &self.name {
            Some(name) => format!("Authored {} · {name}", self.index),
            None => format!("Authored {} · node {}", self.index, self.node_index),
        }
    }
}

#[derive(Debug, Clone)]
pub struct ConsoleCamera {
    pub stem: String,
    pub map: u32,
    pub projection: CameraProjectionState,
    pub placement: ScreenPlacement,
    pub world: MatrixRows,
    /// The console's own `+0x278`, for checking this port's recomputation.
    pub stored_scale_x: f32,
}

impl ConsoleCamera {
    #[must_use]
    pub fn label(&self) -> String {
        format!("Console {} · map {}", self.stem, self.map)
    }

    pub fn scale_deviation(&self) -> io::Result<f32> {
        let camera = GameCamera::new(&self.projection, self.placement, &self.world)?;
        Ok((camera.screen_scales()[0] - self.stored_scale_x).abs())
    }
}

/// Which camera the viewing area draws with.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CameraPreset {
    Entry,
    /// The existing orthographic inspection orbit, fitted to the map bounds.
    Orbit,
    /// The free-fly camera, through the engine projection.
    FreeFly,
    /// The map's own authored camera at this index.
    Authored(usize),
    /// The console-frame preset with this stem.
    Console(String),
}

impl CameraPreset {
    /// The command-line spelling: `orbit`, `free-fly`, `authored:N`,
    /// `console:<stem>`. A bare stem is a console preset and a bare number an
    /// authored index, so `--map-camera camera_move` works.
    pub fn parse(text: &str) -> io::Result<Self> {
        let text = text.trim();
        if text.eq_ignore_ascii_case("entry") {
            return Ok(Self::Entry);
        }
        if text.eq_ignore_ascii_case("orbit") {
            return Ok(Self::Orbit);
        }
        if text.eq_ignore_ascii_case("free-fly") || text.eq_ignore_ascii_case("freefly") {
            return Ok(Self::FreeFly);
        }
        if let Some(rest) = text.strip_prefix("authored:") {
            return rest
                .trim()
                .parse::<usize>()
                .map(Self::Authored)
                .map_err(|error| other(format!("authored camera index: {error}")));
        }
        if let Some(rest) = text.strip_prefix("console:") {
            let rest = rest.trim();
            if rest.is_empty() {
                return Err(other("console camera preset needs a savestate stem"));
            }
            return Ok(Self::Console(rest.to_owned()));
        }
        if let Ok(index) = text.parse::<usize>() {
            return Ok(Self::Authored(index));
        }
        if text.is_empty() {
            return Err(other("empty camera preset"));
        }
        Ok(Self::Console(text.to_owned()))
    }
    /// The spelling [`Self::parse`] accepts, for reports and the UI.
    #[must_use]
    pub fn name(&self) -> String {
        match self {
            Self::Entry => "entry".to_owned(),
            Self::Orbit => "orbit".to_owned(),
            Self::FreeFly => "free-fly".to_owned(),
            Self::Authored(index) => format!("authored:{index}"),
            Self::Console(stem) => format!("console:{stem}"),
        }
    }
}

/// One camera resolved for a frame: what the colour pass needs and what the
/// report says produced it.
#[derive(Debug, Clone)]
pub struct ResolvedCamera {
    pub clip: MatrixRows,
    pub view: MatrixRows,
    /// `letterbox_viewport`'s rectangle inside the capture target, or `None`
    /// for the orbit, which has no display aspect of its own.
    pub viewport: Option<[u32; 4]>,
    /// True when the projection is `GameCamera`'s rather than the orthographic
    /// inspection lens. The reduced-effects report reads this.
    pub game_projection: bool,
    /// The camera itself, when there is one. `ScenePass::prepare` takes it for
    /// the near-plane policy and the depth key, the shadow pass takes its
    /// `+0x278` for the sideways branch, and the report reads
    /// [`Self::game_projection`] from whether it is present.
    pub camera: Option<GameCamera>,
    pub summary: String,
}

// ------------------------------------------------------- prepared map scenes

/// One placement of the slot-3 chain, as `map_scene::prepare` reported it.
#[derive(Debug, Clone)]
pub struct PlacementFacts {
    pub model_index: u32,
    pub tree_index: usize,
    pub segment_index: usize,
    pub nodes: usize,
    pub items: usize,
    pub hidden_at_spawn: usize,
    pub hidden_by_script: usize,

    pub hidden_by_script_nodes: Vec<u32>,
    /// `(node, name)` for each of `hidden_by_script_nodes`, so a report can say
    /// *which* nodes the entry script took rather than only how many.
    pub hidden_by_script_named: Vec<(u32, Option<String>)>,

    pub visibility_nodes: Vec<lycoris_render::map_scene::RuntimeVisibilityNode>,
    /// CLodGroup levels; the camera selects which level's members draw.
    pub lod_groups: Vec<lycoris_render::map_scene::LodGroup>,
    /// `(node, name)` for each node the FSS hides at spawn.
    pub hidden_at_spawn_named: Vec<(u32, Option<String>)>,

    pub zone_named: Vec<(u32, Option<String>)>,
    /// Nodes the selected [`map_scene::ZoneSelection`] removed.
    pub hidden_by_zone_named: Vec<(u32, Option<String>)>,
    pub lights: usize,
    /// True when a terrain group bound to a node of this tree.
    pub receiver: bool,
}

/// One authored map light, named for the inspector.
#[derive(Debug, Clone)]
pub struct LightFacts {
    pub tree_index: usize,
    pub node_index: u32,
    pub name: Option<String>,
    pub caster: bool,
}

/// One world-clock schedule band, for the day-frame control's band readout.
#[derive(Debug, Clone)]
pub struct ScheduleFacts {
    pub script: usize,
    pub bands: Vec<u32>,
    pub selected_band: Option<usize>,
}

#[derive(Debug, Clone)]
pub(crate) struct LiveDayBindings {
    ambient_seed: AmbientSeed,
    ambient_writer: DayWriter,
    schedules: Vec<DaySchedule>,
}

impl ScheduleFacts {
    /// `hh:mm:ss` of the selected band, or the reason there is none.
    #[must_use]
    pub fn selected_label(&self) -> String {
        match self.selected_band.and_then(|index| self.bands.get(index)) {
            Some(second) => format!(
                "band {} at {:02}:{:02}:{:02}",
                self.selected_band.unwrap_or_default(),
                second / 3600,
                (second / 60) % 60,
                second % 60
            ),
            None => "no band at or below this frame".to_owned(),
        }
    }
}

/// Everything one prepared map hands the GPU and the inspector. Produced on a
/// decoding worker; it owns its bytes and holds no borrow of the archive.
#[derive(Debug)]
pub struct PreparedMap {
    pub map: u32,
    pub disk: u32,
    /// The VFS address of the slot-3 chain, the label every report carries.
    pub address: String,
    /// The decoded slot-3 scene chain: the package `build_scene` draws.
    pub scene: Vec<u8>,

    pub capture_mode: u8,
    /// Ordinary mesh visibility can be applied to draw indices while keeping
    /// the geometry resident. Capture filters and map-owned shadow casters
    /// still require the complete package visibility path.
    pub(crate) retain_camera_visibility: bool,

    pub terrain_data: Option<Vec<u8>>,
    pub terrain_present: bool,
    pub controls: EnvironmentControls,
    pub placements: Vec<PlacementFacts>,
    pub terrain: Vec<TerrainFacts>,
    pub lights: Vec<LightFacts>,
    pub schedules: Vec<ScheduleFacts>,
    /// Immutable ambient/fog/schedule bindings retained across world-clock
    /// frames. `None` names a structural decode refusal already present in
    /// [`Self::unsupported`].
    pub(crate) live_day: Option<LiveDayBindings>,
    pub cameras: Vec<AuthoredCamera>,
    /// The engine-state ambient for this day frame, when it could be decoded.
    pub ambient: Option<MapAmbient>,

    pub live_lights: Option<lycoris_render::lighting::LiveLightRates>,

    pub scripts: Option<Vec<u8>>,

    pub animation: Option<Vec<u8>>,

    pub pose: Option<lycoris_render::map_pose::MapPose>,
    /// `map_scene::prepare`'s own counts, unchanged.
    pub report: map_scene::MapSceneReport,
    /// Why the scene pass cannot submit this chain, when it cannot. `None`
    /// means the GPU path accepts it.
    pub blocked: Option<String>,
    /// Anything the preparation could not answer, named rather than dropped.
    pub unsupported: Vec<String>,
}

/// One `RLF2` group, flattened for display.
#[derive(Debug, Clone)]
pub struct TerrainFacts {
    pub group: usize,
    pub kind: Option<GroupKind>,
    pub id: u8,
    pub triangles: usize,
    pub disabled: bool,
    pub selected: bool,
    pub attached_tree: Option<usize>,
    pub attached_node: Option<u32>,
    pub attached_name: Option<String>,
}

impl PreparedMap {
    /// True when a terrain group bound to a scene object, which is what makes
    /// this package a shadow receiver.
    #[must_use]
    pub fn is_receiver(&self) -> bool {
        self.report.terrain_attached != 0
    }
    /// Every node the chosen slot-2 script hides, as `(tree ordinal, node)` for
    /// `scene_pass::ScenePackage::hidden_nodes`.
    ///
    /// Empty under `ScriptVisibility::Ignore`, because the preparation resolved
    /// no override at all — that is the configuration `render_baseline.json`
    /// was frozen under, and this method does not second-guess it.
    #[must_use]
    pub fn script_hidden_nodes(&self) -> Vec<(usize, u32)> {
        let mut nodes = Vec::new();
        for placement in &self.placements {
            for node in &placement.hidden_by_script_nodes {
                nodes.push((placement.tree_index, *node));
            }
        }
        nodes
    }

    #[must_use]
    pub fn live_hidden_nodes(
        &self,
        visibility: &lycoris_engine::background::BackgroundVisibility,
        landscape: &lycoris_engine::background::LandscapeVisibility,
    ) -> Vec<(usize, u32)> {
        compose_live_hidden_nodes(
            &self.placements,
            &self.terrain,
            self.script_hidden_nodes(),
            visibility,
            landscape,
        )
    }

    /// Whether slot 0 draws at all: its display write, unless a later
    /// ChangeBgZone showed "Zone" objects of a hidden map, which are then
    /// drawn alone ([`Self::live_hidden_nodes`] hides the rest per object).
    #[must_use]
    pub fn display_visible(
        &self,
        visibility: &lycoris_engine::background::BackgroundVisibility,
    ) -> bool {
        visibility.display(0).unwrap_or(true)
            || zone_draws_while_hidden(&self.placements, visibility)
    }
}

fn compose_live_hidden_nodes(
    placements: &[PlacementFacts],
    terrain: &[TerrainFacts],
    initial: Vec<(usize, u32)>,
    visibility: &lycoris_engine::background::BackgroundVisibility,
    landscape: &lycoris_engine::background::LandscapeVisibility,
) -> Vec<(usize, u32)> {
    use std::collections::BTreeSet;

    let mut hidden: BTreeSet<(usize, u32)> = initial.into_iter().collect();
    for op in visibility.ops().iter().filter(|op| op.slot == 0) {
        for placement in placements {
            for node in &placement.visibility_nodes {
                let matched = node.name.as_deref().is_some_and(|name| op.matches(name));
                let descendant = op.with_children
                    && placement.visibility_nodes.iter().any(|root| {
                        root.name.as_deref().is_some_and(|name| op.matches(name))
                            && node_is_descendant(
                                node.node_index,
                                root.node_index,
                                &placement.visibility_nodes,
                            )
                    });
                if matched || descendant {
                    let key = (placement.tree_index, node.node_index);
                    if op.value < 0.5 {
                        hidden.insert(key);
                    } else {
                        hidden.remove(&key);
                    }
                }
            }
        }
    }

    for op in landscape.ops().iter().filter(|op| op.slot == 0) {
        let Some(group) = terrain.iter().find(|group| {
            group
                .kind
                .is_some_and(|kind| kind.index() == usize::from(op.kind))
                && group.id == op.id
        }) else {
            continue;
        };
        let (Some(tree), Some(node)) = (group.attached_tree, group.attached_node) else {
            continue;
        };
        if op.hidden {
            hidden.insert((tree, node));
        } else {
            hidden.remove(&(tree, node));
        }
    }
    // ChangeBgZone 273D0C: a "Zone" object's +0x6C no-render bit, while that
    // write is later than the slot's display write. It only adds: the
    // writers above own bit 0x40, which a clear bit 0 does not undo. When the
    // display write hid the map and a later zone shows objects, the map is
    // drawn per object: every object keeps its own bit 0 (SetNoRenderFlag
    // 239020 for its class, ChangeBgZone for "Zone" names).
    let per_object = zone_draws_while_hidden(placements, visibility);
    for placement in placements {
        for node in &placement.visibility_nodes {
            let name = node.name.as_deref().unwrap_or_default();
            let no_render = if per_object {
                visibility.object_no_render(0, name, node.class.0, node.class.1)
            } else {
                visibility.zone_hidden(0, name) == Some(true)
            };
            if no_render {
                hidden.insert((placement.tree_index, node.node_index));
            }
        }
    }
    hidden.into_iter().collect()
}

/// SetBgDisp 274328 hid the slot and a later ChangeBgZone 273D60 showed at
/// least one "Zone" object again. Otherwise the whole-map display answer
/// stands and no object needs its own bit.
fn zone_draws_while_hidden(
    placements: &[PlacementFacts],
    visibility: &lycoris_engine::background::BackgroundVisibility,
) -> bool {
    visibility.zone_overrides_display(0)
        && placements.iter().any(|placement| {
            placement.visibility_nodes.iter().any(|node| {
                node.name
                    .as_deref()
                    .and_then(|name| visibility.zone_hidden(0, name))
                    == Some(false)
            })
        })
}

impl PreparedMap {
    pub fn apply_live_state(
        &mut self,
        controls: EnvironmentControls,
        map_animation_frame: Option<f32>,
        objects: &[lycoris_engine::world::map_object_animation::Frame],
    ) -> io::Result<()> {
        debug_assert!(!self.controls.requires_preparation(&controls));
        let day_frame = controls.day_frame;
        let (ambient, live_lights, pose) = if let Some(phases) = controls.environment_phases {
            (
                self.live_ambient_at_frame(day_frame, phases.ambient)?,
                self.live_light_rates_with_objects_at_frame(
                    phases.background,
                    map_animation_frame,
                    objects,
                )?,
                self.map_pose_with_objects_at_frame(
                    phases.background,
                    map_animation_frame,
                    objects,
                )?,
            )
        } else {
            (
                self.live_ambient_at(day_frame)?,
                self.live_light_rates_with_objects_for_day(
                    day_frame,
                    map_animation_frame,
                    objects,
                )?,
                self.map_pose_with_objects_for_day(day_frame, map_animation_frame, objects)?,
            )
        };

        self.ambient = ambient;
        self.live_lights = Some(live_lights);
        self.pose = pose;
        if let Some(live) = self.live_day.as_ref() {
            for (facts, schedule) in self.schedules.iter_mut().zip(&live.schedules) {
                facts.selected_band = schedule.band_at_day_frame(day_frame);
            }
            self.report.selected_band_second = live.schedules.first().and_then(|schedule| {
                schedule
                    .band_at_day_frame(day_frame)
                    .and_then(|index| schedule.bands.get(index))
                    .map(|band| band.second)
            });
        }
        self.report.day_frame = day_frame;
        self.report.background = controls.background.rgb;
        self.controls = controls;
        Ok(())
    }

    /// What this prepared map costs the 512 MiB package cache.
    ///
    /// **Capacity**-based, the rule `playback-session.md` §9 fixed for the
    /// session's own byte accounting: `clear()` releases nothing, so a figure
    /// built from lengths would understate a retained buffer. The two decoded
    /// chains dominate — the slot-3 scene the pass submits and the slot-5
    /// `RLF2` the shadow plane is queried against — and the row vectors are
    /// counted rather than assumed small.
    #[must_use]
    pub fn retained_bytes(&self) -> usize {
        let rows = self.placements.capacity() * std::mem::size_of::<PlacementFacts>()
            + self.terrain.capacity() * std::mem::size_of::<TerrainFacts>()
            + self.lights.capacity() * std::mem::size_of::<LightFacts>()
            + self.schedules.capacity() * std::mem::size_of::<ScheduleFacts>()
            + self.cameras.capacity() * std::mem::size_of::<AuthoredCamera>();
        let hides: usize = self
            .placements
            .iter()
            .map(|placement| placement.hidden_by_script_nodes.capacity() * 4)
            .sum();
        let schedule_rows = self.live_day.as_ref().map_or(0, |live| {
            live.schedules.capacity() * std::mem::size_of::<DaySchedule>()
                + live
                    .schedules
                    .iter()
                    .map(|schedule| {
                        schedule.bands.capacity()
                            * std::mem::size_of::<lycoris_render::map_scene::DayBand>()
                    })
                    .sum::<usize>()
        });
        self.scene.capacity()
            + self.terrain_data.as_ref().map_or(0, Vec::capacity)
            + self.scripts.as_ref().map_or(0, Vec::capacity)
            + self.animation.as_ref().map_or(0, Vec::capacity)
            + self.address.capacity()
            + rows
            + hides
            + schedule_rows
    }

    pub fn live_ambient_at(&self, day_frame: f64) -> io::Result<Option<MapAmbient>> {
        let Some(live) = self.live_day.as_ref() else {
            return Ok(None);
        };
        let channel = lycoris_render::ambient::sample_day_channels(
            self.animation.as_deref(),
            NODE_LIMIT,
            lycoris_formats::fas::Limits::default(),
            day_frame,
        )?;
        MapAmbient::resolve_with_channel(
            live.ambient_seed.clone(),
            live.ambient_writer.clone(),
            &live.schedules,
            day_frame,
            channel,
        )
        .map(Some)
    }

    pub fn live_ambient_at_frame(
        &self,
        clock_day: f64,
        frame: f32,
    ) -> io::Result<Option<MapAmbient>> {
        let Some(live) = self.live_day.as_ref() else {
            return Ok(None);
        };
        let channel = lycoris_render::ambient::sample_channels_at_frame(
            self.animation.as_deref(),
            NODE_LIMIT,
            lycoris_formats::fas::Limits::default(),
            frame,
        )?;
        MapAmbient::resolve_with_channel(
            live.ambient_seed.clone(),
            live.ambient_writer.clone(),
            &live.schedules,
            clock_day,
            channel,
        )
        .map(Some)
    }
    pub fn live_fog_at_frames(
        &self,
        distance: f32,
        colour_control: Option<f32>,
    ) -> io::Result<Option<lycoris_render::fog::FogState>> {
        let Some(live) = self.live_day.as_ref() else {
            return Ok(None);
        };
        let channels = lycoris_render::fog::sample_fog_at_frames(
            self.animation.as_deref(),
            NODE_LIMIT,
            lycoris_formats::fas::Limits::default(),
            distance,
            colour_control,
        )?;
        lycoris_render::fog::FogState::resolve(
            lycoris_render::fog::record_from_seed(&live.ambient_seed),
            channels,
        )
        .map(Some)
    }

    pub fn live_fog_at(&self, day_frame: f64) -> io::Result<Option<lycoris_render::fog::FogState>> {
        let Some(live) = self.live_day.as_ref() else {
            return Ok(None);
        };
        let channels = lycoris_render::fog::sample_day_fog(
            self.animation.as_deref(),
            NODE_LIMIT,
            lycoris_formats::fas::Limits::default(),
            day_frame,
        )?;
        lycoris_render::fog::FogState::resolve(
            lycoris_render::fog::record_from_seed(&live.ambient_seed),
            channels,
        )
        .map(Some)
    }

    pub fn play_frames_from_records(
        &self,
        records: &[(String, f32)],
    ) -> io::Result<Vec<lycoris_engine::world::map_object_animation::Frame>> {
        let mut frames = Vec::new();
        if records.is_empty() {
            return Ok(frames);
        }
        let segments = chain::segments(&self.scene, NODE_LIMIT)?;
        let Some(segment) = segments.iter().find(|segment| segment.magic == *b"FSS\0") else {
            return Ok(frames);
        };
        let tree = ssf::parse(segment, NODE_LIMIT, NODE_LIMIT)?;
        frames.try_reserve(records.len()).map_err(other)?;
        for (name, frame) in records {
            let bytes = name.as_bytes();
            let Some(index) = tree.nodes.iter().position(|node| {
                node.name.is_some_and(|raw| {
                    raw.starts_with(bytes) && raw.get(bytes.len()).copied().unwrap_or(0) == 0
                })
            }) else {
                continue;
            };
            let mut stored = [0u8; 16];
            let copied = bytes.len().min(stored.len());
            stored[..copied].copy_from_slice(&bytes[..copied]);
            frames.push(lycoris_engine::world::map_object_animation::Frame {
                node: index,
                name: stored,
                frame: *frame,
                written_this_run: true,
            });
        }
        Ok(frames)
    }

    pub fn live_light_rates_with_objects_for_day(
        &self,
        day_frame: f64,
        map_animation_frame: Option<f32>,
        objects: &[lycoris_engine::world::map_object_animation::Frame],
    ) -> io::Result<lycoris_render::lighting::LiveLightRates> {
        live_light_rates_with_objects(
            &self.lights,
            self.animation.as_deref(),
            day_frame,
            map_animation_frame,
            objects,
        )
    }

    pub fn live_light_rates_with_objects_at_frame(
        &self,
        frame: f32,
        map_frame: Option<f32>,
        objects: &[lycoris_engine::world::map_object_animation::Frame],
    ) -> io::Result<lycoris_render::lighting::LiveLightRates> {
        let names: Vec<_> = self
            .lights
            .iter()
            .filter_map(|light| light.name.as_deref())
            .collect();
        lycoris_render::lighting::sample_live_light_rates_with_objects_at_frame(
            self.animation.as_deref(),
            NODE_LIMIT,
            lycoris_formats::fas::Limits::default(),
            frame,
            map_frame,
            objects,
            &names,
        )
    }
    pub fn map_pose_with_objects_at_frame(
        &self,
        frame: f32,
        map_frame: Option<f32>,
        objects: &[lycoris_engine::world::map_object_animation::Frame],
    ) -> io::Result<Option<lycoris_render::map_pose::MapPose>> {
        self.map_pose_with_objects_and_root_at_frame(frame, map_frame, objects, None)
    }

    pub fn map_pose_with_objects_and_root_at_frame(
        &self,
        frame: f32,
        map_frame: Option<f32>,
        objects: &[lycoris_engine::world::map_object_animation::Frame],
        root_position: Option<(usize, [f32; 3])>,
    ) -> io::Result<Option<lycoris_render::map_pose::MapPose>> {
        if std::env::var_os("LYCORIS_MAP_POSE")
            .is_some_and(|value| value.to_string_lossy().eq_ignore_ascii_case("off"))
        {
            return Ok(None);
        }
        lycoris_render::map_pose::sample_map_pose_with_objects_and_root_at_frame(
            &self.scene,
            self.animation.as_deref(),
            NODE_LIMIT,
            lycoris_formats::fas::Limits::default(),
            frame,
            map_frame,
            objects,
            root_position,
        )
    }

    pub fn map_pose_with_objects_at(
        &self,
        map_animation_frame: Option<f32>,
        objects: &[lycoris_engine::world::map_object_animation::Frame],
    ) -> io::Result<Option<lycoris_render::map_pose::MapPose>> {
        self.map_pose_with_objects_for_day(self.controls.day_frame, map_animation_frame, objects)
    }

    pub fn map_pose_with_objects_for_day(
        &self,
        day_frame: f64,
        map_animation_frame: Option<f32>,
        objects: &[lycoris_engine::world::map_object_animation::Frame],
    ) -> io::Result<Option<lycoris_render::map_pose::MapPose>> {
        if std::env::var_os("LYCORIS_MAP_POSE")
            .is_some_and(|value| value.to_string_lossy().eq_ignore_ascii_case("off"))
        {
            return Ok(None);
        }
        lycoris_render::map_pose::sample_map_pose_with_objects(
            &self.scene,
            self.animation.as_deref(),
            NODE_LIMIT,
            lycoris_formats::fas::Limits::default(),
            day_frame,
            map_animation_frame,
            objects,
        )
    }
    /// One line for the browser: what the preparation produced.
    #[must_use]
    pub fn summary(&self) -> String {
        format!(
            "{} placements · {} draw items · {} nodes · {} hidden · {} terrain groups \
             ({} attached, {} triangles) · {} lights ({} casters)",
            self.report.trees,
            self.report.objects_placed,
            self.report.nodes_placed,
            self.report.objects_hidden(),
            self.report.terrain_groups,
            self.report.terrain_attached,
            self.report.terrain_triangles,
            self.report.lights,
            self.report.shadow_lights,
        )
    }
}

fn node_is_descendant(
    node: u32,
    root: u32,
    nodes: &[lycoris_render::map_scene::RuntimeVisibilityNode],
) -> bool {
    let mut current = Some(node);
    for _ in 0..=nodes.len() {
        let Some(index) = current else { return false };
        if index == root {
            return true;
        }
        current = nodes
            .iter()
            .find(|candidate| candidate.node_index == index)
            .and_then(|candidate| candidate.parent);
    }
    false
}

/// Prepare one map archive: `map_scene::prepare_archive`, the authored cameras
/// of every tree in the chain, and the engine-state ambient for the requested
/// day frame.
///
/// No GPU, no window, no source reads: the archive was already read by the
/// loading coordinator, so this runs on a decoding worker exactly like a model
/// package's structure scan.
#[allow(clippy::too_many_lines)]
pub fn prepare(
    archive: &PreparedMapArchive,
    controls: &EnvironmentControls,
    limit: usize,
) -> io::Result<PreparedMap> {
    let options = controls.scene_options();
    let scene = map_scene::prepare_archive(archive, limit, &options)?;
    let bytes = archive
        .decode_attachment(map_scene::SCENE_SLOT, limit)?
        .ok_or_else(|| other("map archive has no slot 3 scene chain"))?;

    let mut unsupported = Vec::new();
    for row in &scene.report.unsupported {
        unsupported.push(format!(
            "{} tree {:?} node {:?}: {}",
            row.stage, row.tree, row.node, row.reason
        ));
    }

    let mut receiver_trees: Vec<usize> = Vec::new();
    let mut terrain = Vec::new();
    terrain.try_reserve(scene.terrain.len()).map_err(other)?;
    for record in &scene.terrain {
        if let Some(attachment) = &record.attachment
            && !receiver_trees.contains(&attachment.tree_index)
        {
            receiver_trees.try_reserve(1).map_err(other)?;
            receiver_trees.push(attachment.tree_index);
        }
        terrain.push(TerrainFacts {
            group: record.group,
            kind: record.kind,
            id: record.id,
            triangles: record.triangles,
            disabled: record.disabled,
            selected: record.selected,
            attached_tree: record.attachment.as_ref().map(|a| a.tree_index),
            attached_node: record.attachment.as_ref().map(|a| a.node_index),
            attached_name: record.attachment.as_ref().and_then(|a| a.name.clone()),
        });
    }

    let mut placements = Vec::new();
    placements
        .try_reserve(scene.placements.len())
        .map_err(other)?;
    let mut lights = Vec::new();
    for placement in &scene.placements {
        placements.push(PlacementFacts {
            model_index: placement.model_index,
            tree_index: placement.tree_index,
            segment_index: placement.segment_index,
            nodes: placement.nodes,
            items: placement.list.items.len(),
            hidden_at_spawn: placement.hidden_at_spawn.len(),
            hidden_by_script: placement.hidden_by_script.len(),
            hidden_by_script_nodes: placement
                .hidden_by_script
                .iter()
                .map(|hidden| hidden.node_index)
                .collect(),
            hidden_by_script_named: named_nodes(&placement.hidden_by_script),
            visibility_nodes: placement.visibility_nodes.clone(),
            lod_groups: placement.lod_groups.clone(),
            hidden_at_spawn_named: named_nodes(&placement.hidden_at_spawn),
            zone_named: named_nodes(&placement.zone_nodes),
            hidden_by_zone_named: named_nodes(&placement.hidden_by_zone),
            lights: placement.lights.len(),
            receiver: receiver_trees.contains(&placement.tree_index),
        });
        lights.try_reserve(placement.lights.len()).map_err(other)?;
        for light in &placement.lights {
            lights.push(LightFacts {
                tree_index: light.tree_index,
                node_index: light.node_index,
                name: light.name.clone(),
                caster: light.record.casts_shadow != 0,
            });
        }
    }

    let mut schedules = Vec::new();
    schedules
        .try_reserve(scene.schedules.len())
        .map_err(other)?;
    for schedule in &scene.schedules {
        let mut bands = Vec::new();
        bands.try_reserve(schedule.bands.len()).map_err(other)?;
        bands.extend(schedule.bands.iter().map(|band| band.second));
        schedules.push(ScheduleFacts {
            script: schedule.script,
            bands,
            selected_band: schedule.selected_band,
        });
    }

    let (cameras, camera_refusals) = authored_cameras(&bytes)?;
    unsupported.extend(camera_refusals);

    let animation = archive.decode_attachment(ANIMATION_SLOT, limit)?;
    let live_day = match live_day_bindings(&bytes, animation.as_deref(), &scene.schedules) {
        Ok(bindings) => Some(bindings),
        Err(error) => {
            unsupported.push(format!("live day bindings: {error}"));
            None
        }
    };
    let ambient = match live_day.as_ref() {
        Some(live) => match resolve_ambient(animation.as_deref(), live, controls.day_frame) {
            Ok(ambient) => Some(ambient),
            Err(error) => {
                unsupported.push(format!("ambient: {error}"));
                None
            }
        },
        None => None,
    };

    let live_lights =
        match live_light_rates(&lights, animation.as_deref(), controls.day_frame, None) {
            Ok(rates) => Some(rates),
            Err(error) => {
                unsupported.push(format!("live light rate: {error}"));
                None
            }
        };

    let pose = match lycoris_render::map_pose::sample_map_pose(
        &bytes,
        animation.as_deref(),
        NODE_LIMIT,
        lycoris_formats::fas::Limits::default(),
        controls.day_frame,
        None,
    ) {
        Ok(pose) => pose,
        Err(error) => {
            unsupported.push(format!("map animation pose: {error}"));
            None
        }
    };

    let terrain_data = archive.decode_attachment(map_scene::TERRAIN_SLOT, limit)?;
    let scripts = archive.decode_attachment(map_scene::SCRIPT_SLOT, limit)?;
    let blocked = submission_blocker(&bytes)?;
    let capture_mode = lycoris_render::wave_filter::package_capture_mode(&bytes)?;
    let retain_camera_visibility = supports_retained_camera_visibility(&bytes)?;
    Ok(PreparedMap {
        map: archive.map,
        disk: archive.file.disk.0,
        address: format!("{}/{}~0", archive.file.disk.0, map_scene::SCENE_SLOT),
        scene: bytes,
        capture_mode,
        retain_camera_visibility,
        terrain_data,
        terrain_present: archive.attachments()[map_scene::TERRAIN_SLOT - 1].is_some(),
        controls: *controls,
        placements,
        terrain,
        lights,
        schedules,
        live_day,
        cameras,
        ambient,
        live_lights,
        scripts,
        animation,
        pose,
        report: scene.report,
        blocked,
        unsupported,
    })
}

fn supports_retained_camera_visibility(bytes: &[u8]) -> io::Result<bool> {
    let segments = chain::segments(bytes, NODE_LIMIT)?;
    for segment in &segments {
        if matches!(&segment.magic, b"LFVW" | b"LFLB") {
            return Ok(false);
        }
        if segment.magic != *b"FSS\0" {
            continue;
        }
        let tree = ssf::parse(segment, NODE_LIMIT, NODE_LIMIT)?;
        if !tree.multipass_contexts()?.is_empty() {
            return Ok(false);
        }
        for node in &tree.nodes {
            if matches!(node.category(), 0 | 2) && node.node_type() == 1 {
                let passes = node.multipass_membership()?;
                if node.shadow_flags()? != 0 || passes.direct_pass != 0 || passes.clone_passes != 0
                {
                    return Ok(false);
                }
            }
        }
    }
    Ok(true)
}

pub fn live_light_rates(
    lights: &[LightFacts],
    animation: Option<&[u8]>,
    day_frame: f64,
    map_animation_frame: Option<f32>,
) -> io::Result<lycoris_render::lighting::LiveLightRates> {
    live_light_rates_with_objects(lights, animation, day_frame, map_animation_frame, &[])
}

pub fn live_light_rates_with_objects(
    lights: &[LightFacts],
    animation: Option<&[u8]>,
    day_frame: f64,
    map_animation_frame: Option<f32>,
    objects: &[lycoris_engine::world::map_object_animation::Frame],
) -> io::Result<lycoris_render::lighting::LiveLightRates> {
    let mut names: Vec<&str> = Vec::new();
    names.try_reserve(lights.len()).map_err(other)?;
    for light in lights {
        if let Some(name) = light.name.as_deref() {
            names.push(name);
        }
    }
    lycoris_render::lighting::sample_live_light_rates_with_objects(
        animation,
        NODE_LIMIT,
        lycoris_formats::fas::Limits::default(),
        day_frame,
        map_animation_frame,
        objects,
        &names,
    )
}

/// Why `ScenePass::build_scene` would refuse this chain, or `None`.
///
/// `scene_pass` evaluates every node's world matrix through
/// `lycoris_assets::transform::evaluate_tree`, which visits the classes
/// `composes_hierarchy_matrix` names and **refuses** — rather than guessing — a node whose
/// parent is a class it never instantiated. That refusal is a property of the
/// archive, so it is found here, with the offending pair's own category and
/// type, instead of surfacing as a bare error at upload time.
fn submission_blocker(scene: &[u8]) -> io::Result<Option<String>> {
    let segments = chain::segments(scene, NODE_LIMIT)?;
    for (index, segment) in segments
        .iter()
        .enumerate()
        .filter(|(_, segment)| segment.magic == *b"FSS\0")
    {
        let tree = ssf::parse(segment, NODE_LIMIT, NODE_LIMIT)?;
        if lycoris_assets::transform::evaluate_tree(
            &tree,
            NodeMatrices {
                base: IDENTITY,
                world: IDENTITY,
            },
            ScaleFlagMode::ForceInherit,
            NODE_LIMIT,
        )
        .is_ok()
        {
            continue;
        }
        let hierarchy = tree.hierarchy()?;
        // `evaluate_tree`'s own eligibility test, so the pair this names is
        // the pair it refused.
        let visits = |node: &ssf::Node<'_>| {
            lycoris_assets::transform::composes_hierarchy_matrix(node.category(), node.node_type())
        };
        for (node_index, node) in tree.nodes.iter().enumerate() {
            if !visits(node) {
                continue;
            }
            let Some(parent) = hierarchy.parents.get(node_index).copied().flatten() else {
                continue;
            };
            let Some(owner) = tree.nodes.get(parent) else {
                continue;
            };
            if owner.category() == 3 || visits(owner) {
                continue;
            }
            return Ok(Some(format!(
                "tree segment {index}: node {node_index} (category {} type {}) is parented to \
                 node {parent} (category {} type {}), a class lycoris_assets::transform::\
                 evaluate_tree never instantiates, so it refuses the whole tree and the scene \
                 pass cannot submit this map",
                node.category(),
                node.node_type(),
                owner.category(),
                owner.node_type(),
            )));
        }
        return Ok(Some(format!(
            "tree segment {index}: lycoris_assets::transform::evaluate_tree refuses this tree, \
             so the scene pass cannot submit this map"
        )));
    }
    Ok(None)
}

fn live_day_bindings(
    scene: &[u8],
    animation: Option<&[u8]>,
    schedules: &[DaySchedule],
) -> io::Result<LiveDayBindings> {
    let segments = chain::segments(scene, NODE_LIMIT)?;
    Ok(LiveDayBindings {
        ambient_seed: lycoris_render::ambient::seed_from_package(
            &segments, NODE_LIMIT, NODE_LIMIT,
        )?,
        ambient_writer: lycoris_render::ambient::day_writer(
            animation,
            NODE_LIMIT,
            lycoris_formats::fas::Limits::default(),
        )?,
        schedules: schedules.to_vec(),
    })
}

fn resolve_ambient(
    animation: Option<&[u8]>,
    live: &LiveDayBindings,
    day_frame: f64,
) -> io::Result<MapAmbient> {
    let channel = lycoris_render::ambient::sample_day_channels(
        animation,
        NODE_LIMIT,
        lycoris_formats::fas::Limits::default(),
        day_frame,
    )?;
    MapAmbient::resolve_with_channel(
        live.ambient_seed.clone(),
        live.ambient_writer.clone(),
        &live.schedules,
        day_frame,
        channel,
    )
}

pub fn authored_cameras(scene: &[u8]) -> io::Result<(Vec<AuthoredCamera>, Vec<String>)> {
    let segments = chain::segments(scene, NODE_LIMIT)?;
    let basis = CameraProjectionState::background_defaults(640, 448);
    let mut cameras = Vec::new();
    let mut refused = Vec::new();
    for (tree_segment, segment) in segments
        .iter()
        .enumerate()
        .filter(|(_, segment)| segment.magic == *b"FSS\0")
    {
        let tree = ssf::parse(segment, NODE_LIMIT, NODE_LIMIT)?;
        let bound = lycoris_assets::camera::bind(&tree, &segments, NODE_LIMIT)?;
        if bound.is_empty() {
            continue;
        }
        let worlds = match lycoris_assets::lights::evaluate_tree(
            &tree,
            &segments,
            NodeMatrices {
                base: IDENTITY,
                world: IDENTITY,
            },
            ScaleFlagMode::ForceInherit,
            NODE_LIMIT,
        ) {
            Ok(worlds) => worlds,
            Err(error) => {
                refused.try_reserve(1).map_err(other)?;
                refused.push(format!(
                    "cameras: tree segment {tree_segment} binds {} camera node(s) whose pose \
                     could not be evaluated statically ({error}); they are not offered as presets",
                    bound.len()
                ));
                continue;
            }
        };
        cameras.try_reserve(bound.len()).map_err(other)?;
        for camera in &bound {
            let Some(matrices) = worlds.get(camera.node_index).copied().flatten() else {
                continue;
            };
            let name = tree.nodes.get(camera.node_index).and_then(|node| {
                node.name.map(|raw| {
                    String::from_utf8_lossy(raw)
                        .trim_end_matches('\0')
                        .to_owned()
                })
            });
            cameras.push(AuthoredCamera {
                index: cameras.len(),
                tree_segment,
                node_index: camera.node_index,
                name,
                projection: CameraProjectionState::from_loaded_basis(&basis, &camera.record),
                world: matrices.world,
                target_node: camera.target_node,
            });
        }
    }
    Ok((cameras, refused))
}

// ----------------------------------------------- console-frame camera reports

/// Read every `<stem>.camera.json` in `directory` that names a map id.
///
/// Missing directory is not an error: the console frames are workspace
/// evidence, so a run without them simply offers no console presets and says
/// so. A file that does not carry the fields is skipped with its name.
pub fn load_console_cameras(directory: &Path) -> (Vec<ConsoleCamera>, Vec<String>) {
    let mut cameras = Vec::new();
    let mut refusals = Vec::new();
    if directory.as_os_str().is_empty() {
        refusals.push(
            "console camera reports are not configured; supply --console-frames <directory> to enable console presets".to_owned(),
        );
        return (cameras, refusals);
    }
    let Ok(entries) = std::fs::read_dir(directory) else {
        refusals.push(format!(
            "no console-frame reports at {}; console camera presets are unavailable",
            directory.display()
        ));
        return (cameras, refusals);
    };
    let mut paths: Vec<PathBuf> = entries
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .filter(|path| path.to_string_lossy().ends_with(".camera.json"))
        .collect();
    paths.sort();
    for path in paths {
        let stem = path
            .file_name()
            .map(|name| name.to_string_lossy().replace(".camera.json", ""))
            .unwrap_or_default();
        match std::fs::read_to_string(&path).map_err(|error| error.to_string()) {
            Ok(text) => match parse_console_camera(&stem, &text) {
                Ok(camera) => cameras.push(camera),
                Err(error) => refusals.push(format!("{stem}: {error}")),
            },
            Err(error) => refusals.push(format!("{stem}: {error}")),
        }
    }
    (cameras, refusals)
}

/// Build a [`ConsoleCamera`] from one `lycoris.savestate.camera.v1` report.
///
/// The report is this workspace's own output, so the fields are read by name
/// rather than through a JSON object model: nothing here needs a dependency,
/// and a missing field is a named refusal instead of a default.
pub fn parse_console_camera(stem: &str, text: &str) -> io::Result<ConsoleCamera> {
    let number = |key: &str| -> io::Result<f64> {
        json_number(text, key).ok_or_else(|| other(format!("no \"{key}\" in the camera report")))
    };
    let vector = |key: &str, wanted: usize| -> io::Result<Vec<f64>> {
        let values = json_numbers(text, key)
            .ok_or_else(|| other(format!("no \"{key}\" array in the camera report")))?;
        if values.len() != wanted {
            return Err(other(format!(
                "\"{key}\" has {} values, not {wanted}",
                values.len()
            )));
        }
        Ok(values)
    };
    let map = number("map_id")?;
    if !(0.0..1000.0).contains(&map) {
        return Err(other("map id outside GetMapFileNumber's range"));
    }
    let world_values = vector("world_matrix_90", 16)?;
    let mut world = IDENTITY;
    for (index, value) in world_values.iter().enumerate() {
        world[index / 4][index % 4] = *value as f32;
    }
    let minimum = vector("viewport_min_290", 4)?;
    let maximum = vector("viewport_max_2a0", 4)?;
    let projection = CameraProjectionState {
        fog: CameraFogCullingFields::from_constructor(),
        ratio_27c: number("aspect_27c")? as f32,
        viewport_290: std::array::from_fn(|index| minimum[index] as f32),
        viewport_2a0: std::array::from_fn(|index| maximum[index] as f32),
        scale_254: number("zoom_254")? as f32,
        scale_258: number("zoom_258")? as f32,
        angle_260: number("fov_260")? as f32,
        field_274: number("factor_274")? as f32,
        flag_3dd: u8::from(number("auto_near_3dd")? != 0.),
    };
    let placement = ScreenPlacement {
        centre_284: number("screen_centre_284")? as f32,
        centre_288: number("screen_centre_288")? as f32,
        shake_3f0: number("shake_3f0")? as f32,
        shake_3f4: number("shake_3f4")? as f32,
        depth_3cc: number("zmin_3cc")? as f32,
        depth_3d0: number("zmax_3d0")? as f32,
    };
    Ok(ConsoleCamera {
        stem: stem.to_owned(),
        map: map as u32,
        projection,
        placement,
        world,
        stored_scale_x: number("scale_x_278")? as f32,
    })
}

/// The byte range of the value that follows `"key":`, or `None`.
pub fn json_value_at<'a>(text: &'a str, key: &str) -> Option<&'a str> {
    let needle = format!("\"{key}\"");
    let mut from = 0usize;
    while let Some(found) = text.get(from..).and_then(|rest| rest.find(&needle)) {
        let after = from + found + needle.len();
        let rest = text.get(after..)?;
        let trimmed = rest.trim_start();
        if let Some(value) = trimmed.strip_prefix(':') {
            return Some(value.trim_start());
        }
        from = after;
    }
    None
}

/// The number `"key"` names, anywhere in the report.
pub fn json_number(text: &str, key: &str) -> Option<f64> {
    let value = json_value_at(text, key)?;
    let end = value
        .find(|c: char| !matches!(c, '0'..='9' | '-' | '+' | '.' | 'e' | 'E'))
        .unwrap_or(value.len());
    value.get(..end)?.parse().ok()
}

/// The flat number array `"key"` names.
fn json_numbers(text: &str, key: &str) -> Option<Vec<f64>> {
    let value = json_value_at(text, key)?.strip_prefix('[')?;
    let end = value.find(']')?;
    let mut numbers = Vec::new();
    for item in value.get(..end)?.split(',') {
        let item = item.trim();
        if item.is_empty() {
            continue;
        }
        numbers.push(item.parse().ok()?);
    }
    Some(numbers)
}

// ------------------------------------------------------------ the view state

/// Where the Maps viewing area is in its load cycle.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LoadState {
    /// Nothing selected.
    Idle,
    /// A preparation is in flight on the loading service.
    Loading,
    /// A prepared map is displayed.
    Ready,
    /// The preparation failed; the reason is in [`MapViewState::message`].
    Failed,
    /// Cancel was pressed before the preparation finished.
    Cancelled,
}

/// A camera preset offered by the UI, with why it is or is not selectable.
#[derive(Debug, Clone)]
pub struct PresetEntry {
    pub preset: CameraPreset,
    pub label: String,
    pub enabled: bool,
    pub reason: &'static str,
}

/// The Maps workspace's own state. Holds no GPU resource and no device: the
/// application's redraw reads it and does the uploading, exactly as the model
/// path does.
pub struct MapViewState {
    pub controls: EnvironmentControls,
    pub texture_filter: crate::materials::TextureFilter,
    pub orbit: Camera,
    pub free_fly: FreeFly,
    preset: CameraPreset,
    /// The map the last [`Self::select`] asked for.
    requested: Option<u32>,
    prepared: Option<Box<PreparedMap>>,
    state: LoadState,
    message: Option<String>,
    /// Incremented whenever the displayed scene must be rebuilt on the GPU.
    generation: u64,
    built: u64,
    camera_dirty: bool,
    console: Vec<ConsoleCamera>,
    console_refusals: Vec<String>,
    /// The reduced-effects facts of the scene that was last built.
    facts: Option<SceneFacts>,
    /// The time of day the map is viewed at, in minutes. The authority for
    /// [`EnvironmentControls::day_frame`], which is its `0..120` quotient.
    clock_minutes: u32,
    /// The map's own animation clock and the play records its entry script
    /// started, run from map entry.
    pub animation: crate::map_workspace::MapAnimation,
    /// The node tree the inspector shows, with the operator's own hides.
    pub nodes: crate::map_workspace::NodeTree,
    /// The facing-gate list the displayed scene was built with. Resolved from
    /// the camera the scene is drawn at, so it is stored here rather than
    /// recomputed: `scene_pass::content_key` keys the retained content on the
    /// composed hide list and two answers would refuse every replacement.
    facing_hidden: Vec<(usize, u32)>,
    /// The refusals the gate reported for the current camera.
    facing_refusals: Vec<String>,
    /// The gate answered differently from the list the scene in flight was
    /// built with. Consumed by [`MapViewState::mark_built`], which is the only
    /// place that can invalidate a build without cancelling it.
    facing_dirty: bool,
}

impl Default for MapViewState {
    fn default() -> Self {
        let (console, console_refusals) = load_console_cameras(Path::new(DEFAULT_CONSOLE_FRAMES));
        Self {
            // The Maps workspace opens in daylight. Command-line captures use
            // the separately configured environment controls.
            controls: EnvironmentControls {
                day_frame: crate::map_workspace::day_frame_of_clock(
                    crate::map_workspace::DEFAULT_CLOCK_MINUTES,
                ),
                ..EnvironmentControls::default()
            },
            texture_filter: crate::materials::TextureFilter::default(),
            orbit: Camera::default(),
            free_fly: FreeFly::default(),
            // The Maps workspace opens on the map's entry camera.
            preset: CameraPreset::Entry,
            requested: None,
            prepared: None,
            state: LoadState::Idle,
            message: None,
            generation: 0,
            built: 0,
            camera_dirty: false,
            console,
            console_refusals,
            facts: None,
            clock_minutes: crate::map_workspace::DEFAULT_CLOCK_MINUTES,
            animation: crate::map_workspace::MapAnimation::default(),
            nodes: crate::map_workspace::NodeTree::default(),
            facing_hidden: Vec::new(),
            facing_refusals: Vec::new(),
            facing_dirty: false,
        }
    }
}

impl MapViewState {
    pub fn set_texture_filter(&mut self, filter: crate::materials::TextureFilter) {
        if self.texture_filter != filter {
            self.texture_filter = filter;
            self.generation = self.generation.saturating_add(1);
        }
    }
    /// Rebuild the displayed scene at the next redraw.
    ///
    /// A renderer preference that lives in the material library rather than in
    /// this state — the minification mode, whose selection is process-wide —
    /// has no field here to compare, so the settings menu says so directly.
    pub fn invalidate_scene(&mut self) {
        self.generation = self.generation.saturating_add(1);
    }
    #[must_use]
    pub fn state(&self) -> LoadState {
        self.state
    }
    #[must_use]
    pub fn message(&self) -> Option<&str> {
        self.message.as_deref()
    }
    #[must_use]
    pub fn requested(&self) -> Option<u32> {
        self.requested
    }
    #[must_use]
    pub fn prepared(&self) -> Option<&PreparedMap> {
        self.prepared.as_deref()
    }
    #[must_use]
    pub fn preset(&self) -> &CameraPreset {
        &self.preset
    }
    #[must_use]
    pub fn console_refusals(&self) -> &[String] {
        &self.console_refusals
    }
    #[must_use]
    pub fn facts(&self) -> Option<&SceneFacts> {
        self.facts.as_ref()
    }
    /// The console presets recorded on this map, in stem order.
    #[must_use]
    pub fn console_for(&self, map: u32) -> Vec<&ConsoleCamera> {
        self.console
            .iter()
            .filter(|camera| camera.map == map)
            .collect()
    }

    /// Ask for `map`. Returns true when the caller must start a preparation
    /// job; selecting the map already shown is not a reload.
    pub fn select(&mut self, map: u32) -> bool {
        if self.requested == Some(map)
            && matches!(self.state, LoadState::Loading | LoadState::Ready)
        {
            return false;
        }
        self.requested = Some(map);
        self.prepared = None;
        self.facts = None;
        self.state = LoadState::Loading;
        self.message = None;
        self.generation = self.generation.wrapping_add(1);
        // A preset chosen for the previous map cannot be assumed to exist on
        // this one. The entry camera always does: every map has either a
        // `RailCam` node or a stand table, and a map with neither still
        // resolves through the stand-frame arm with its reason stated.
        if matches!(
            self.preset,
            CameraPreset::Authored(_) | CameraPreset::Console(_)
        ) {
            self.preset = CameraPreset::Entry;
        }
        true
    }

    /// Ask for `map` again even if it is already shown: an environment control
    /// that changes which records exist needs the scene prepared afresh.
    pub fn reselect(&mut self) -> bool {
        let Some(map) = self.requested else {
            return false;
        };
        self.requested = None;
        let restore = self.preset.clone();
        let started = self.select(map);
        self.preset = restore;
        started
    }

    /// Cancel a preparation in flight. A finished map stays displayed.
    pub fn cancel(&mut self) {
        if self.state == LoadState::Loading {
            self.state = LoadState::Cancelled;
            self.message = Some("map preparation cancelled".to_owned());
            self.requested = None;
        }
    }

    /// Record the loading service's answer.
    pub fn finish(&mut self, map: u32, result: Result<Box<PreparedMap>, String>) {
        if self.requested != Some(map) {
            // A late answer for a map the user has moved on from is dropped,
            // not displayed: the selection is the request, not the reply order.
            return;
        }
        match result {
            Ok(prepared) => {
                self.free_fly = FreeFly::default();
                self.state = LoadState::Ready;
                self.message = None;
                self.prepared = Some(prepared);

                self.animation.ticks = 0;
                self.facing_hidden.clear();
                self.facing_refusals.clear();
                let controls = self.controls;
                if let Some(prepared) = self.prepared.as_deref() {
                    let mut animation = std::mem::take(&mut self.animation);
                    animation.attach(
                        prepared,
                        controls,
                        crate::map_workspace::PlayScanLimits::default(),
                    );
                    self.animation = animation;
                }

                self.animation.ticks = self.animation.settle_ticks();
                if self.animation.ticks > 0 {
                    self.apply_animation();
                }
                self.rebuild_nodes();
                self.generation = self.generation.wrapping_add(1);
            }
            Err(error) => {
                self.state = LoadState::Failed;
                self.message = Some(error);
                self.prepared = None;
            }
        }
    }

    /// Every preset for the shown map, selectable or explained.
    pub fn presets(&self) -> Vec<PresetEntry> {
        let mut entries = vec![
            PresetEntry {
                preset: CameraPreset::Entry,
                label: "Map entry (StandPos / rail rest)".to_owned(),
                enabled: self.prepared.is_some(),
                reason: "the entry camera is resolved from the prepared map's stand table and                          its own RailCam node",
            },
            PresetEntry {
                preset: CameraPreset::Orbit,
                label: "Orbit (inspection)".to_owned(),
                enabled: true,
                reason: "",
            },
            PresetEntry {
                preset: CameraPreset::FreeFly,
                label: "Free fly (game projection)".to_owned(),
                enabled: true,
                reason: "",
            },
        ];
        let Some(prepared) = self.prepared() else {
            return entries;
        };
        for camera in &prepared.cameras {
            entries.push(PresetEntry {
                preset: CameraPreset::Authored(camera.index),
                label: camera.label(),
                enabled: true,
                reason: "",
            });
        }
        if prepared.cameras.is_empty() {
            entries.push(PresetEntry {
                preset: CameraPreset::Authored(0),
                label: "Authored cameras".to_owned(),
                enabled: false,
                reason: "this map's slot-3 chain binds no category 0/2 type-3 camera node",
            });
        }
        let console = self.console_for(prepared.map);
        for camera in &console {
            entries.push(PresetEntry {
                preset: CameraPreset::Console(camera.stem.clone()),
                label: camera.label(),
                enabled: true,
                reason: "",
            });
        }
        if console.is_empty() {
            entries.push(PresetEntry {
                preset: CameraPreset::Console(String::new()),
                label: "Console frames".to_owned(),
                enabled: false,
                reason: "no configured console camera report names this map",
            });
        }
        entries
    }

    /// Select a preset. A preset that does not resolve is refused with a
    /// reason and the previous one is kept.
    pub fn set_preset(&mut self, preset: CameraPreset) -> Result<(), String> {
        match &preset {
            CameraPreset::Authored(index) => {
                let count = self.prepared().map_or(0, |map| map.cameras.len());
                if *index >= count {
                    return Err(format!(
                        "authored camera {index} does not exist: this map binds {count}"
                    ));
                }
            }
            CameraPreset::Console(stem) => {
                let map = self.prepared().map(|prepared| prepared.map);
                let found = self
                    .console
                    .iter()
                    .find(|camera| camera.stem == *stem)
                    .ok_or_else(|| format!("no console-frame camera report named {stem}"))?;
                if map.is_some_and(|map| map != found.map) {
                    return Err(format!(
                        "console camera {stem} was recorded on map {}, not the shown map",
                        found.map
                    ));
                }
            }
            CameraPreset::Entry => {
                if self.prepared().is_none() {
                    return Err(
                        "the entry camera is resolved from the prepared map's own stand table \
                         and RailCam node; no map is prepared"
                            .to_owned(),
                    );
                }
            }
            CameraPreset::Orbit | CameraPreset::FreeFly => {}
        }
        self.preset = preset;
        self.camera_dirty = true;
        Ok(())
    }

    /// Note that the camera moved without the scene changing.
    pub fn touch_camera(&mut self) {
        self.camera_dirty = true;
    }
    pub fn take_camera_dirty(&mut self) -> bool {
        std::mem::take(&mut self.camera_dirty)
    }
    /// True when the GPU scene is older than the prepared one.
    #[must_use]
    pub fn needs_build(&self) -> bool {
        self.state == LoadState::Ready && self.built != self.generation && self.prepared.is_some()
    }
    /// Record that the GPU scene now matches the prepared one.
    pub fn mark_built(&mut self, facts: Option<SceneFacts>) {
        self.built = self.generation;
        self.facts = facts;
        self.camera_dirty = false;
        if std::mem::take(&mut self.facing_dirty) {
            // The facing gate answered for the camera this build resolved, and
            // its answer is part of the submission's hide list. Ask for one
            // more build at the new list; the second answer equals the first,
            // so this converges immediately.
            self.generation = self.generation.wrapping_add(1);
            self.rebuild_nodes();
        }
    }
    #[must_use]
    pub fn generation(&self) -> u64 {
        self.generation
    }

    /// The time of day the map is viewed at, in minutes past midnight.
    #[must_use]
    pub fn clock_minutes(&self) -> u32 {
        self.clock_minutes
    }

    /// The gate list the displayed scene was built with.
    #[must_use]
    pub fn facing_hidden(&self) -> &[(usize, u32)] {
        &self.facing_hidden
    }

    /// What the gate could not decide at the current camera.
    #[must_use]
    pub fn facing_refusals(&self) -> &[String] {
        &self.facing_refusals
    }

    /// Everything the next build must not submit beyond the entry script's own
    /// hides: the facing gate at the drawn camera and the operator's tick
    /// boxes.
    #[must_use]
    pub fn extra_hidden(&self) -> Vec<(usize, u32)> {
        let mut hidden = self.facing_hidden.clone();
        hidden.extend(self.nodes.operator_hidden_nodes());
        hidden.sort_unstable();
        hidden.dedup();
        hidden
    }

    /// Record the gate's answer for the camera the scene is drawn at. A changed
    /// answer invalidates the built scene, because the hide list is part of the
    /// retained content's identity.
    pub fn set_facing_hidden(&mut self, hidden: Vec<(usize, u32)>, refusals: Vec<String>) -> bool {
        self.facing_refusals = refusals;
        if self.facing_hidden == hidden {
            return false;
        }
        self.facing_hidden = hidden;
        // Not a generation bump: the scene this answer belongs to is still
        // being built, and `mark_built` would record the bumped generation as
        // already built. `mark_built` consumes the flag instead.
        self.facing_dirty = true;
        true
    }

    /// Consume a pending gate change outside a build: the camera moved without
    /// the scene changing, so the next redraw must rebuild at the new list.
    pub fn invalidate_for_facing(&mut self) {
        if std::mem::take(&mut self.facing_dirty) {
            self.generation = self.generation.wrapping_add(1);
            self.rebuild_nodes();
        }
    }

    /// Rebuild the node tree for the displayed map at the current gate answer.
    pub fn rebuild_nodes(&mut self) {
        let facing = self.facing_hidden.clone();
        if let Some(prepared) = self.prepared.as_deref() {
            self.nodes.rebuild(prepared, &facing, NODE_LIMIT);
        }
    }

    pub fn apply_animation(&mut self) -> bool {
        self.animation.resolve();
        let frame = self.animation.evaluated_frame();
        let objects = self.animation.frames().to_vec();
        let controls = self.controls;
        let Some(prepared) = self.prepared.as_mut() else {
            return false;
        };
        if let Err(error) = prepared.apply_live_state(controls, frame, &objects) {
            self.message = Some(format!(
                "map animation evaluation failed; the retained map remains visible: {error}"
            ));
            return false;
        }
        self.generation = self.generation.wrapping_add(1);
        true
    }

    /// Apply an environment control change, starting a re-preparation when the
    /// change alters which records exist.
    ///
    /// Returns true when a preparation job must be started.
    pub fn apply_controls(&mut self, controls: EnvironmentControls) -> bool {
        if controls == self.controls {
            return false;
        }
        let reprepare = self.controls.requires_preparation(&controls);
        self.controls = controls;
        self.camera_dirty = true;
        if reprepare {
            return self.reselect();
        }

        self.clock_minutes = crate::map_workspace::clock_minutes_of_day_frame(controls.day_frame);
        if let Some(prepared) = self.prepared.as_deref() {
            let mut animation = std::mem::take(&mut self.animation);
            animation.attach(
                prepared,
                controls,
                crate::map_workspace::PlayScanLimits::default(),
            );
            self.animation = animation;
        }
        if !self.apply_animation() {
            self.generation = self.generation.wrapping_add(1);
        }
        false
    }

    /// Resolve the selected preset into the matrices the colour pass needs.
    pub fn resolve_camera(
        &self,
        centre: [f32; 3],
        extent: f32,
        target: CaptureTarget,
    ) -> io::Result<ResolvedCamera> {
        match &self.preset {
            CameraPreset::Entry => {
                let prepared = self
                    .prepared()
                    .ok_or_else(|| other("no prepared map for the entry camera"))?;
                let entry = crate::map_workspace::entry_camera(
                    prepared,
                    self.controls.display,
                    extent,
                    NODE_LIMIT,
                    NODE_LIMIT,
                )?;
                let camera = crate::map_workspace::entry_game_camera(&entry)?;
                let stand = match (&entry.stand, &entry.stand_pose) {
                    (Some(stand), Some(pose)) => format!(
                        ", stand {} at {pose:?} heading {:.1} deg",
                        stand.index,
                        stand.rotation[1].to_degrees()
                    ),
                    _ => ", no usable stand record".to_owned(),
                };
                let authored = match entry.authored_index {
                    Some(index) => format!(" (authored camera {index})"),
                    None => String::new(),
                };
                self.resolve_game_camera(
                    &camera,
                    target,
                    format!(
                        "map entry camera: {}{authored}, eye {:?} target {:?}{stand}, {:?}; {}",
                        entry.source.label(),
                        entry.eye,
                        entry.target,
                        self.controls.display,
                        entry.notes.join("; "),
                    ),
                )
            }
            CameraPreset::Orbit => {
                let (clip, view) = crate::inspection_camera::matrices(self.orbit, centre, extent)?;
                Ok(ResolvedCamera {
                    clip,
                    view,
                    viewport: None,
                    game_projection: false,
                    camera: None,
                    summary: format!(
                        "inspection orbit yaw {:.1} pitch {:.1} zoom {:.2}, fitted to {centre:?} extent {extent}",
                        self.orbit.yaw, self.orbit.pitch, self.orbit.zoom
                    ),
                })
            }
            CameraPreset::FreeFly => {
                let mut state = CameraProjectionState::background_defaults(640, 448);
                view::apply_system_zoom(&mut state, self.controls.display, 1.0)?;
                let world = self.free_fly.world()?;
                let camera = GameCamera::new(&state, ScreenPlacement::default(), &world)?;
                self.resolve_game_camera(
                    &camera,
                    target,
                    format!(
                        "free fly at {:?} yaw {:.1} pitch {:.1}, background camera defaults \
                         (640x448 basis), {:?}",
                        self.free_fly.position,
                        self.free_fly.yaw,
                        self.free_fly.pitch,
                        self.controls.display
                    ),
                )
            }
            CameraPreset::Authored(index) => {
                let prepared = self
                    .prepared()
                    .ok_or_else(|| other("no prepared map for an authored camera"))?;
                let authored = prepared
                    .cameras
                    .get(*index)
                    .ok_or_else(|| other(format!("authored camera {index} does not exist")))?;
                let mut state = authored.projection;
                view::apply_system_zoom(&mut state, self.controls.display, 1.0)?;
                let camera = GameCamera::new(&state, ScreenPlacement::default(), &authored.world)?;
                self.resolve_game_camera(
                    &camera,
                    target,
                    format!(
                        "{} (tree segment {}, node {}, target {:?}), {:?}",
                        authored.label(),
                        authored.tree_segment,
                        authored.node_index,
                        authored.target_node,
                        self.controls.display
                    ),
                )
            }
            CameraPreset::Console(stem) => {
                let console = self
                    .console
                    .iter()
                    .find(|camera| camera.stem == *stem)
                    .ok_or_else(|| other(format!("no console camera named {stem}")))?;

                let camera =
                    GameCamera::new(&console.projection, console.placement, &console.world)?;
                self.resolve_game_camera(
                    &camera,
                    target,
                    format!(
                        "console frame {} (map {}), live +0x278 {} against this port's {}, \
                         near {} far {}",
                        console.stem,
                        console.map,
                        console.stored_scale_x,
                        camera.screen_scales()[0],
                        camera.near(),
                        camera.far(),
                    ),
                )
            }
        }
    }

    fn resolve_game_camera(
        &self,
        camera: &GameCamera,
        target: CaptureTarget,
        summary: String,
    ) -> io::Result<ResolvedCamera> {
        Ok(ResolvedCamera {
            clip: camera.wgpu_clip()?,
            view: *camera.view(),
            viewport: Some(view::letterbox_viewport(
                target.width,
                target.height,
                self.controls.display.display_aspect(),
            )?),
            game_projection: true,
            camera: Some(*camera),
            summary,
        })
    }
}

// -------------------------------------------------------------- the GPU side

/// The Maps viewing area's own offscreen scene and its egui texture.
///
/// Held by the application beside the model path's `GeometryView`, never by
/// the shell: the shell records what it wants shown and the redraw uploads it.
pub struct MapGpu {
    /// The [`MapViewState::generation`] this scene was built for. A newer one
    /// means the prepared map or an environment control changed under it.
    pub generation: u64,
    pub view: GeometryView,
    pub texture: egui::TextureId,
    /// The bindings the records were shaded with, kept so a camera change can
    /// re-run the shadow pass against the same manager list.
    pub lights: Option<crate::materials::LightBindings>,
    /// The prepared shadow pass. A camera change re-prepares it only when
    /// [`MapShadows::camera_dependent`] says a plane read the camera; the flat
    /// branch's two height queries do not, so an all-flat scene reuses it.
    pub shadows: MapShadows,
}

/// The clear colour `RS_BACKGROUND` names, on the pass's linear `Rgba8Unorm`
/// target: a stored byte maps to itself.
#[must_use]
pub fn clear_colour(background: BackgroundColour) -> wgpu::Color {
    wgpu::Color {
        r: f64::from(background.rgb[0]) / 255.,
        g: f64::from(background.rgb[1]) / 255.,
        b: f64::from(background.rgb[2]) / 255.,
        a: 1.,
    }
}

/// Build the offscreen scene for one prepared map.
///
/// The whole slot-3 chain is one package, drawn at the map origin with
/// `model_index` 0 and `receiver` taken from the terrain: a map whose `RLF2`
/// groups bound to scene objects is what the console paints before the shadow
/// resolve. Lights are the map's own authored `TGIL` records, and the ambient
/// is the engine state `lycoris_render::ambient` decoded for this day frame.
///
/// The bindings come back with the view: [`prepare_shadows`] runs the manager
/// walk again per caster and must see exactly the lights the records were
/// shaded with, not a second decode of the same package.
pub(crate) fn build_scene(
    owner: &crate::scene_pass::ordered_alpha_admission::Owner,
    prepared: &PreparedMap,
    target: CaptureTarget,
    options: SceneOptions,
    ambient_override: Option<[f32; 4]>,
    extra_hidden: &[(usize, u32)],
) -> io::Result<(
    GeometryView,
    Option<crate::materials::LightBindings>,
    Vec<String>,
)> {
    if let Some(reason) = &prepared.blocked {
        return Err(other(reason.clone()));
    }
    let (lights, mut notes) = map_lights(prepared, ambient_override);
    // The entry script's hides, resolved by `map_scene::prepare` under
    // `controls.script_visibility` and applied at submission. Under
    // `ScriptVisibility::Ignore` the preparation resolves none, so this is
    // empty and the build is the authored-visibility one.
    let mut hidden_nodes = prepared.script_hidden_nodes();
    if !hidden_nodes.is_empty() {
        notes.try_reserve(1).map_err(other)?;
        notes.push(hidden_nodes_note(&hidden_nodes));
    }
    // Everything else this picture must not submit: the facing gate at the
    // camera it is drawn from (`crate::map_workspace::facing_hidden_nodes`) and the operator's
    // own node-tree tick boxes. Both are camera- or operator-dependent, so they
    // are resolved once by the caller and handed in rather than recomputed
    // here: `scene_pass::content_key` keys retained content on this list, and
    // two independently computed answers make every replacement refuse.
    if !extra_hidden.is_empty() {
        hidden_nodes
            .try_reserve(extra_hidden.len())
            .map_err(other)?;
        hidden_nodes.extend_from_slice(extra_hidden);
        hidden_nodes.sort_unstable();
        hidden_nodes.dedup();
    }
    apply_hide_probe(prepared.map, &mut hidden_nodes);

    let live = map_live_placement(prepared);
    if let Some(pose) = &prepared.pose {
        notes.try_reserve(1).map_err(other)?;
        notes.push(pose.summary());
    }
    let view = GeometryView::new_with_live_scene_owned(
        owner,
        &[map_package(prepared, &hidden_nodes, true)],
        &[live],
        target,
        options,
        lights.as_ref(),
    )?;
    Ok((view, lights, notes))
}

#[must_use]
pub fn map_lights(
    prepared: &PreparedMap,
    ambient_override: Option<[f32; 4]>,
) -> (Option<crate::materials::LightBindings>, Vec<String>) {
    map_lights_at(prepared, ambient_override, None)
}

#[must_use]
pub fn tick_map_lighting(
    base: &crate::materials::LightBindings,
    ambient: Option<&MapAmbient>,
    rates: Option<&lycoris_render::lighting::LiveLightRates>,
) -> (crate::materials::LightBindings, Vec<String>) {
    let mut bindings = base.clone();
    if let Some(ambient) = ambient {
        bindings.ambient = ambient.selected(bindings.hemisphere_390(ambient.manager_310));
        bindings.ambient_source = ambient.source;
    }
    let mut notes = Vec::new();
    let live_rate_off = std::env::var_os("LYCORIS_LIGHT_RATE")
        .is_some_and(|value| value.to_string_lossy().eq_ignore_ascii_case("off"));
    if !live_rate_off && let Some(rates) = rates {
        match bindings.apply_live_light_rates(rates.clone()) {
            Ok(rows) => notes.extend(rows),
            Err(error) => notes.push(format!(
                "lighting: the live light rate for {} could not be applied at this tick ({error}), \
                 so the lights keep the structurally prepared intensity",
                base.source
            )),
        }
    }
    (bindings, notes)
}

#[must_use]
pub fn map_lights_at(
    prepared: &PreparedMap,
    ambient_override: Option<[f32; 4]>,
    rates: Option<&lycoris_render::lighting::LiveLightRates>,
) -> (Option<crate::materials::LightBindings>, Vec<String>) {
    let mut notes = Vec::new();
    let mut lights =
        match crate::materials::LightBindings::from_packages(&prepared.address, &[&prepared.scene])
        {
            Ok(lights) => Some(lights.unwrap_or_else(|| {
                crate::materials::LightBindings::empty(prepared.address.clone())
            })),
            Err(error) => {
                notes.push(format!(
                    "lighting: {} binds authored lights whose static pose walk refused ({error}), \
                     so every record keeps its stored vertex colour",
                    prepared.address
                ));
                None
            }
        };
    if let Some(bindings) = &mut lights {
        if let Some(pose) = &prepared.pose
            && let Err(error) = bindings.apply_map_pose(pose)
        {
            notes.push(format!(
                "lighting: animated map light matrix could not be applied ({error})"
            ));
        }
        match (ambient_override, &prepared.ambient) {
            (Some(value), _) => {
                bindings.ambient = value;
                bindings.ambient_source = AmbientSource::Substituted;
            }
            (None, Some(map)) => {
                bindings.ambient = map.selected(bindings.hemisphere_390(map.manager_310));
                bindings.ambient_source = map.source;
            }
            (None, None) => {}
        }

        let live_rate_off = std::env::var_os("LYCORIS_LIGHT_RATE")
            .is_some_and(|value| value.to_string_lossy().eq_ignore_ascii_case("off"));
        if live_rate_off {
            notes.push(
                "lighting: LYCORIS_LIGHT_RATE=off, so every light keeps create tree's authored light+0x22C instead of the value back ground process holds at this day frame"
                    .to_owned(),
            );
        } else if let Some(rates) = rates.or(prepared.live_lights.as_ref()) {
            match bindings.apply_live_light_rates(rates.clone()) {
                Ok(rows) => notes.extend(rows),
                Err(error) => notes.push(format!(
                    "lighting: the live light rate for {} could not be applied ({error}), so every light keeps create tree's authored +0x22C",
                    prepared.address
                )),
            }
        }
    }
    (lights, notes)
}

#[must_use]
pub fn map_package<'a>(
    prepared: &'a PreparedMap,
    hidden_nodes: &'a [(usize, u32)],
    focus: bool,
) -> ScenePackage<'a> {
    ScenePackage {
        model_camera_binding: None,
        renderer_constructor_flags_59d: None,
        prepared_materials: None,
        label: prepared.address.clone(),
        bytes: &prepared.scene,
        filter_capture_mode: Some(prepared.capture_mode),
        position: [0.; 3],
        model_index: MAP_MODEL_INDEX,
        receiver: prepared.is_receiver(),
        focus,
        hidden_nodes,

        palette_morph: lycoris_formats::palette_morph::LiveParameters::default(),
        node_palette_morphs: &[],
        texture_modifiers: &[],
        static_texture_comparison: false,
        colour_rate: [1.0; 4],
        // Not a bust-up clone: this path draws no portrait.
        bustup: None,
    }
}

/// Append the opt-in map-node differential probe to the engine-owned hide
/// list. The unset path is an empty lookup, and a probe never removes script or
/// camera hides already resolved by the caller.
pub fn apply_hide_probe(map_number: u32, hidden_nodes: &mut Vec<(usize, u32)>) {
    type MapHideSelection = (u32, Vec<(usize, u32)>);
    static HIDE_PROBE: std::sync::OnceLock<Option<MapHideSelection>> = std::sync::OnceLock::new();
    static REPORTED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    let probe = HIDE_PROBE.get_or_init(|| {
        let value = std::env::var("LYCORIS_MAP_HIDE_PROBE").ok()?;
        let (map, nodes) = value.split_once(':')?;
        let nodes = nodes
            .split(',')
            .map(|node| {
                let (tree, node) = node.split_once('/')?;
                Some((tree.parse().ok()?, node.parse().ok()?))
            })
            .collect::<Option<Vec<_>>>()?;
        Some((map.parse().ok()?, nodes))
    });
    let Some((map, nodes)) = probe else {
        return;
    };
    if *map != map_number {
        return;
    }
    hidden_nodes.extend_from_slice(nodes);
    hidden_nodes.sort_unstable();
    hidden_nodes.dedup();
    if !REPORTED.swap(true, std::sync::atomic::Ordering::Relaxed) {
        eprintln!("MAPHIDEPROBE applied map={map} requested={nodes:?} effective={hidden_nodes:?}");
    }
}

#[must_use]
pub fn map_live_placement(prepared: &PreparedMap) -> Option<crate::scene_pass::LivePlacement<'_>> {
    prepared
        .pose
        .as_ref()
        .map(|pose| crate::scene_pass::LivePlacement {
            root: map_root(),
            pose: &pose.pose,
            page: lycoris_render::map_pose::pose_digest_parts(&pose.pose).geometry,
            colour_page: lycoris_render::map_pose::pose_digest_parts(&pose.pose).colour,
            node_colour_rates: &[],
            shadow_colour_rate: [1.0; 4],
        })
}

#[must_use]
pub fn map_root() -> lycoris_assets::transform::NodeMatrices {
    lycoris_assets::transform::NodeMatrices {
        base: IDENTITY,
        world: IDENTITY,
    }
}

/// The one line a build states about the hides it did not submit.
#[must_use]
pub fn hidden_nodes_note(hidden_nodes: &[(usize, u32)]) -> String {
    format!(
        "script visibility: {} node(s) the slot-2 entry script hides with set bg visibility are not submitted ({:?}, as (tree, node))",
        hidden_nodes.len(),
        hidden_nodes,
    )
}

/// Read and prepare one map archive, with no GPU and no window.
///
/// This is [`prepare`] plus the archive read the Maps browser's loading
/// coordinator performs before it, so the playback path can run the **same**
/// preparation from its own loading service without duplicating either half.
/// A map id the datacenter addresses no archive for is `Ok(None)`: absent is
/// not an error, and the caller names it.
pub fn prepare_map(
    source: &dyn lycoris_formats::source::AssetSource,
    map: u32,
    controls: &EnvironmentControls,
    limit: usize,
) -> io::Result<Option<PreparedMap>> {
    let Some(archive) = PreparedMapArchive::load(source, map, limit)? else {
        return Ok(None);
    };
    prepare(&archive, controls, limit).map(Some)
}

#[must_use]
pub fn day_frame_from_world_clock(ticks: i32) -> f64 {
    f64::from(lycoris_engine::world::clock::WorldClock::day_frame_of(
        ticks,
    ))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ShadowBranchKind {
    Authored,
    Flat,
    Sideways,
}

impl ShadowBranchKind {
    pub const fn label(self) -> &'static str {
        match self {
            Self::Authored => "authored plane retained (projection mode 0)",
            Self::Flat => "flat ground (two get height queries)",
            Self::Sideways => "sideways (MakeLookAtMatrix + calc plane)",
        }
    }
}

/// Preserve transient plane evidence without formatting a string per volume
/// during playback preparation. Inspector/capture formatting stays complete.
pub struct ShadowBranch {
    pub kind: ShadowBranchKind,
    caster: i32,
    light: usize,
    mode: u8,
    plane: [f32; 4],
}

impl std::fmt::Display for ShadowBranch {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "caster node {} light {} mode {}: {}, plane {:?}",
            self.caster,
            self.light,
            self.mode,
            self.kind.label(),
            self.plane
        )
    }
}

impl std::fmt::Debug for ShadowBranch {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        std::fmt::Display::fmt(self, f)
    }
}

/// The scene shadow pass for one prepared map, and what it could not do.
pub struct MapShadows {
    pub plan: crate::shadow_pass::SceneShadowPlan,

    pub branches: Vec<ShadowBranch>,
    /// True when a plane came from the sideways branch, whose displacement
    /// `(+0x850 * +0x78) / camera +0x278` reads the camera, so the plan has to
    /// be prepared again when the camera moves. The flat branch's two height
    /// queries do not, so an all-flat scene keeps its plan.
    pub camera_dependent: bool,
    /// `MapTerrain::bind`'s `(attached, total)` `RLF2` group counts.
    pub attached_groups: (usize, usize),
    /// Retained casters whose light selection produced no surviving row.
    pub unselected: usize,
}

impl MapShadows {
    /// No shadow pass ran: every retained caster is unselected, which is what
    /// the reduced-effects report reads as `shadows.pending`.
    #[must_use]
    pub fn none(casters: usize) -> Self {
        Self {
            plan: crate::shadow_pass::SceneShadowPlan::default(),
            branches: Vec::new(),
            camera_dependent: false,
            attached_groups: (0, 0),
            unselected: casters,
        }
    }

    /// One line for the inspector and the capture report.
    #[must_use]
    pub fn summary(&self, casters: usize) -> String {
        format!(
            "{casters} retained casters, {} selected, {} prepared volumes, {} suppressed rows, \
             {} preserved rows; {} of {} RLF2 groups attached; branches {:?}",
            self.plan.selected,
            self.plan.draws.len(),
            self.plan.suppressed,
            self.plan.preserved,
            self.attached_groups.0,
            self.attached_groups.1,
            self.branches,
        )
    }
}

const GLOBAL_SHADOW_LIMIT: u8 = 4;

const SHADOW_BASE_RATE: f32 = 1.0;
/// Volume-extrusion budget, the value the offscreen `--map-scene` path uses.
const SHADOW_TRIANGLE_BUDGET: usize = 1_000_000;

const PROGRAMMABLE_COLOUR_RATE: lycoris_assets::shadow::ProgrammableColourRate =
    lycoris_assets::shadow::ProgrammableColourRate::IDENTITY;
/// `CounterSetup` as the offscreen scene shadow pass declares it: no
/// destination alpha test, and `LYCORIS_SHADOW_PRIME = draw` primes seven
/// (`render-evidence-decisions.md` §3).
pub const SCENE_COUNTER_SETUP: lycoris_assets::shadow::CounterSetup =
    lycoris_assets::shadow::CounterSetup {
        destination_alpha_test: false,
        prime_seven: true,
    };

pub fn prepare_shadows(
    prepared: &PreparedMap,
    scene: &crate::scene_pass::ScenePass,
    lights: Option<&crate::materials::LightBindings>,
    camera: Option<&GameCamera>,
) -> io::Result<MapShadows> {
    let started = (crate::geometry_view::ShadowTimingMode::selected()
        != crate::geometry_view::ShadowTimingMode::Off)
        .then(std::time::Instant::now);
    // Exact-source cache lookup compared the complete map archive every tick.
    // The quiet map303 comparison found fresh binding five times cheaper;
    // retain that measurement fixture, and use the original binding path here.
    let result = prepare_shadows_inner(prepared, scene, lights, camera);
    if let Some(started) = started {
        crate::geometry_view::record_shadow_preparation(
            started.elapsed().as_secs_f64() * 1000.0,
            result.is_err(),
        );
    }
    result
}

fn prepare_shadows_inner(
    prepared: &PreparedMap,
    scene: &crate::scene_pass::ScenePass,
    lights: Option<&crate::materials::LightBindings>,
    camera: Option<&GameCamera>,
) -> io::Result<MapShadows> {
    use crate::shadow_pass::{MapTerrain, SceneShadowPlan};
    let mut shadows = MapShadows {
        plan: SceneShadowPlan::default(),
        branches: Vec::new(),
        camera_dependent: false,
        attached_groups: (0, 0),
        unselected: scene.shadows.len(),
    };
    let casters = scene.shadows.len();

    let bound = prepared
        .terrain_data
        .as_ref()
        .ok_or_else(|| {
            other(format!(
                "map {} carries no slot {} RLF2 chain, so get height has nothing to answer with",
                prepared.map,
                map_scene::TERRAIN_SLOT
            ))
        })
        .and_then(|terrain_data| {
            let limits = map_scene::MapSceneLimits::default();
            let segments = chain::segments(&prepared.scene, NODE_LIMIT)?;
            let landscape =
                lycoris_formats::rlf::parse(terrain_data, limits.groups, limits.triangles)?;
            Ok((segments, landscape, limits))
        });
    let (segments, landscape, limits) = match bound {
        Ok(bound) => bound,
        Err(error) if casters == 0 => {
            shadows.plan.diagnostics.try_reserve(1).map_err(other)?;
            shadows.plan.diagnostics.push(format!(
                "{error}; this map retains no caster either, so no plane was needed"
            ));
            return Ok(shadows);
        }
        Err(error) => return Err(error),
    };
    // The same scale-flag word the receiver's geometry was composed with, so
    // the terrain the plane is queried against is the one on screen.
    let terrain = MapTerrain::bind_with_policy(
        &segments,
        &landscape,
        NODE_LIMIT,
        limits.triangles,
        scene.options.scale_flags,
    );
    let mut terrain = match terrain {
        Ok(terrain) => terrain,
        Err(error) if casters == 0 => {
            shadows.plan.diagnostics.try_reserve(1).map_err(other)?;
            shadows.plan.diagnostics.push(format!(
                "the scene height interface could not be bound ({error}); this map retains no \
                 caster either, so no plane was needed"
            ));
            return Ok(shadows);
        }
        Err(error) => return Err(error),
    };
    prepare_bound_shadows(scene, lights, camera, &mut terrain)
}

fn prepare_bound_shadows(
    scene: &crate::scene_pass::ScenePass,
    lights: Option<&crate::materials::LightBindings>,
    camera: Option<&GameCamera>,
    terrain: &mut crate::shadow_pass::MapTerrain<'_, '_>,
) -> io::Result<MapShadows> {
    use crate::shadow_pass::{
        ScenePlaneSource, SceneShadowPlan, prepare_scene_shadows_with_shared,
    };
    let casters = scene.shadows.len();
    let mut shadows = MapShadows {
        plan: SceneShadowPlan::default(),
        branches: Vec::new(),
        camera_dependent: false,
        attached_groups: (terrain.attached, terrain.groups),
        unselected: casters,
    };
    if casters == 0 {
        shadows.plan.diagnostics.try_reserve(1).map_err(other)?;
        shadows.plan.diagnostics.push(format!(
            "this map archive places no shadow volume object: 0 of its submissions take create tree's shadow branch, so the height interface is bound ({} of {} RLF2 groups attached) and no volume is prepared",
            terrain.attached, terrain.groups
        ));
        return Ok(shadows);
    }
    let Some(bindings) = lights else {
        shadows.plan.diagnostics.try_reserve(1).map_err(other)?;
        shadows.plan.diagnostics.push(
            "no light bindings, so no caster can select a manager light and no volume is prepared"
                .to_owned(),
        );
        return Ok(shadows);
    };
    for (index, caster) in scene.shadows.iter().enumerate() {
        let shared_rate = if caster.native.class
            == lycoris_engine::animation_shadow::ShadowClass::Volume
            && caster.native.node != caster.native.primary
        {
            let Some(rate) = crate::shadow_native::child_shared_rate(
                caster,
                &scene.shadows,
                bindings,
                GLOBAL_SHADOW_LIMIT,
                SHADOW_BASE_RATE,
            )?
            else {
                continue;
            };
            Some(rate)
        } else {
            None
        };
        let sideways = match (camera, caster.parameters) {
            (Some(camera), Some(parameters)) => {
                let state = lycoris_assets::shadow::VolumeShadowState::from_loaded(parameters);
                let center = scene
                    .shadow_sphere_centers
                    .get(index)
                    .copied()
                    .ok_or_else(|| other("retained caster has no bounding-sphere centre"))?;
                Some(lycoris_assets::shadow::SidewaysDistance {
                    object_850: state.sideways_object_850,
                    object_78: lycoris_assets::shadow::update_shadow_depth(
                        0.0,
                        lycoris_assets::shadow::ShadowDepthUpdate::BoundingSphere {
                            center,
                            culling_transform: camera.view(),
                        },
                    )?,
                    camera_278: camera.screen_scales()[0],
                })
            }
            _ => None,
        };
        let mode = caster
            .parameters
            .map_or(0, |parameters| parameters.projection_mode);
        let mut source = ScenePlaneSource::MapTerrain {
            provider: terrain,
            sideways,
        };
        let mut one = prepare_scene_shadows_with_shared(
            std::slice::from_ref(caster),
            bindings,
            GLOBAL_SHADOW_LIMIT,
            SHADOW_BASE_RATE,
            SHADOW_TRIANGLE_BUDGET,
            PROGRAMMABLE_COLOUR_RATE,
            &mut source,
            shared_rate,
        )?;
        // `prepare_scene_shadows` states the caster's index inside the slice
        // it was handed, which is 0 for a one-caster slice. The plan is the
        // scene's, so every draw carries this caster's index in
        // `scene.shadows`: that is what keys the retained volume buffers and
        // what the fog fade reads the view depth for.
        for draw in &mut one.draws {
            draw.caster = index;
        }
        for draw in &mut one.projected {
            draw.caster = index;
        }
        for (caster, _) in &mut one.selected_slots {
            *caster = index;
        }
        shadows.plan.selected_slots.append(&mut one.selected_slots);
        shadows.plan.projected.append(&mut one.projected);
        for draw in &one.draws {
            let branch = if mode == 0 {
                ShadowBranchKind::Authored
            } else if draw.plane[0] == 0.0 && draw.plane[1] == -1.0 && draw.plane[2] == 0.0 {
                ShadowBranchKind::Flat
            } else {
                shadows.camera_dependent = true;
                ShadowBranchKind::Sideways
            };
            shadows.branches.try_reserve(1).map_err(other)?;
            shadows.branches.push(ShadowBranch {
                kind: branch,
                caster: draw.caster_node,
                light: draw.light_index,
                mode,
                plane: draw.plane,
            });
        }
        shadows
            .plan
            .draws
            .try_reserve(one.draws.len())
            .map_err(other)?;
        shadows.plan.draws.append(&mut one.draws);
        shadows
            .plan
            .diagnostics
            .try_reserve(one.diagnostics.len())
            .map_err(other)?;
        shadows.plan.diagnostics.append(&mut one.diagnostics);
        shadows.plan.selected += one.selected;
        shadows.plan.suppressed += one.suppressed;
        shadows.plan.preserved += one.preserved;
    }
    if let Some(cache) = terrain.cache() {
        shadows.plan.diagnostics.try_reserve(1).map_err(other)?;
        shadows.plan.diagnostics.push(format!(
            "background height cache after the last query: height {}, hit flags {:#06x}, normal \
             payload {:#010x}, auxiliary vertex {:?}",
            cache.height, cache.hit_flags, cache.normal_payload, cache.auxiliary_vertex
        ));
    }
    shadows.unselected = casters.saturating_sub(shadows.plan.selected);
    crate::shadow_native::arrange(&scene.shadows, &mut shadows.plan)?;
    Ok(shadows)
}

/// Apply what the last frame's Maps UI asked for: rebuild the scene when the
/// prepared map or an environment control changed, and re-render on a camera
/// change. Failures are reported into the shell, never swallowed.
pub fn sync(
    gpu: &mut Option<MapGpu>,
    shell: &mut crate::shell::Shell,
    render: Option<&egui_wgpu::RenderState>,
) {
    let Some(render) = render else {
        return;
    };
    if shell.map_view.needs_build() {
        let target = CaptureTarget::default();
        let extra_hidden = shell.map_view.extra_hidden();
        let built = {
            let Some(prepared) = shell.map_view.prepared() else {
                return;
            };
            build_scene(
                &crate::scene_pass::ordered_alpha_admission::for_render(render),
                prepared,
                target,
                SceneOptions {
                    texture_filter: shell.map_view.texture_filter,
                    ..SceneOptions::default()
                },
                None,
                &extra_hidden,
            )
            .map(|(view, lights, notes)| (view, lights, notes, prepared.map, prepared.summary()))
            .map_err(|error| error.to_string())
        };
        let built = built.and_then(|(view, lights, notes, map, summary)| {
            for note in notes {
                shell.report_failure(format!("map scene: {note}"));
            }
            // A free-fly camera that has never seen this map starts framed on
            // it; a camera the user has already moved is left alone.
            if shell.map_view.free_fly == FreeFly::default() {
                shell
                    .map_view
                    .free_fly
                    .frame(view.scene().center(), view.scene().extent());
            }
            let camera = match shell.map_view.resolve_camera(
                view.scene().center(),
                view.scene().extent(),
                target,
            ) {
                Ok(camera) => camera,
                Err(error) => return Err(error.to_string()),
            };

            let gate = shell.map_view.prepared().map(|prepared| {
                crate::map_workspace::facing_hidden_nodes(prepared, camera.camera.as_ref())
            });
            if let Some((facing, refusals)) = gate {
                let note = (!facing.is_empty()).then(|| crate::map_workspace::facing_note(&facing));
                if shell.map_view.set_facing_hidden(facing, refusals)
                    && let Some(note) = note
                {
                    shell.note_map_camera(&note);
                }
            }
            // The map's own casters, selected and rated against its terrain.
            // A refusal is reported and leaves the scene shadowless; it never
            // becomes an invented floor.
            let casters = view.scene().shadows.len();
            let shadows = match shell.map_view.prepared() {
                Some(prepared) => prepare_shadows(
                    prepared,
                    view.scene(),
                    lights.as_ref(),
                    camera.camera.as_ref(),
                ),
                None => Err(other("the prepared map disappeared before its shadow pass")),
            };
            let shadows = match shadows {
                Ok(shadows) => shadows,
                Err(error) => {
                    shell.report_failure(format!("map shadows: {error}"));
                    MapShadows::none(casters)
                }
            };
            for diagnostic in &shadows.plan.diagnostics {
                shell.note_map_shadows(diagnostic);
            }
            shell.note_map_shadows(&shadows.summary(casters));
            let volumes = match view.render_scene_shadows_frame(
                &render.device,
                &render.queue,
                &crate::geometry_view::FrameRequest {
                    projected: &[],
                    clip: camera.clip,
                    view: camera.view,
                    viewport: camera.viewport,
                    background: clear_colour(shell.map_view.controls.background),
                    shadows: &[],
                    camera: camera.camera.as_ref(),
                    focus: None,
                    shadow_clip: None,
                },
                &shadows.plan,
                SCENE_COUNTER_SETUP,
            ) {
                Ok(volumes) => volumes,
                Err(error) => return Err(error.to_string()),
            };
            Ok((view, lights, camera, shadows, volumes, map, summary))
        });
        match built {
            Ok((view, lights, camera, shadows, volumes, map, summary)) => {
                let id = {
                    let texture = view.texture.create_view(&Default::default());
                    let mut renderer = render.renderer.write();
                    if let Some(previous) = gpu.take() {
                        renderer.free_texture(&previous.texture);
                    }
                    renderer.register_native_texture(
                        &render.device,
                        &texture,
                        wgpu::FilterMode::Linear,
                    )
                };
                let address = shell
                    .map_view
                    .prepared()
                    .map(|prepared| prepared.address.clone())
                    .unwrap_or_default();
                let mut facts = view.scene_facts_with_shadows(
                    SceneKind::Map,
                    address,
                    volumes,
                    shadows.unselected,
                );
                facts.game_projection = camera.game_projection;
                facts.game_near_plane = camera.camera.is_some();
                let label = format!(
                    "map {map} · {summary} · {} triangles · {} decoded textures · {} unresolved · \
                     {volumes} shadow batches · {}",
                    view.triangles, view.decoded_assets, view.unresolved_assets, camera.summary
                );
                *gpu = Some(MapGpu {
                    generation: shell.map_view.generation(),
                    view,
                    texture: id,
                    lights,
                    shadows,
                });
                shell.map_view.mark_built(Some(facts.clone()));
                shell.set_map_scene(Some(facts), Some((id, label)));
            }
            Err(error) => {
                if let Some(previous) = gpu.take() {
                    render.renderer.write().free_texture(&previous.texture);
                }
                shell.map_view.mark_built(None);
                shell.set_map_scene(None, None);
                shell.report_failure(format!("map scene: {error}"));
            }
        }
        return;
    }
    if !shell.map_view.take_camera_dirty() {
        return;
    }
    let Some(current) = gpu
        .as_mut()
        .filter(|gpu| gpu.generation == shell.map_view.generation())
    else {
        return;
    };
    let target = current.view.target;
    let result = shell
        .map_view
        .resolve_camera(
            current.view.scene().center(),
            current.view.scene().extent(),
            target,
        )
        .and_then(|camera| {
            // The flat branch's planes are the terrain's and do not move with
            // the camera, so the prepared plan stands. A sideways plane reads
            // `+0x78` and `+0x278`, so that scene is prepared again.
            if current.shadows.camera_dependent
                && let Some(prepared) = shell.map_view.prepared()
            {
                current.shadows = prepare_shadows(
                    prepared,
                    current.view.scene(),
                    current.lights.as_ref(),
                    camera.camera.as_ref(),
                )?;
            }
            current.view.render_scene_shadows_frame(
                &render.device,
                &render.queue,
                &crate::geometry_view::FrameRequest {
                    projected: &[],
                    clip: camera.clip,
                    view: camera.view,
                    viewport: camera.viewport,
                    background: clear_colour(shell.map_view.controls.background),
                    shadows: &[],
                    camera: camera.camera.as_ref(),
                    focus: None,
                    shadow_clip: None,
                },
                &current.shadows.plan,
                SCENE_COUNTER_SETUP,
            )?;
            Ok(camera)
        });
    match result {
        Ok(camera) => {
            shell.note_map_camera(&camera.summary);
            // The gate is a per-camera decision, so a camera change can flip a
            // node. The frame just drawn used the previous list; recording the
            // new one asks for one rebuild.
            let gate = shell.map_view.prepared().map(|prepared| {
                crate::map_workspace::facing_hidden_nodes(prepared, camera.camera.as_ref())
            });
            if let Some((facing, refusals)) = gate {
                let note = (!facing.is_empty()).then(|| crate::map_workspace::facing_note(&facing));
                if shell.map_view.set_facing_hidden(facing, refusals) {
                    if let Some(note) = note {
                        shell.note_map_camera(&note);
                    }
                    shell.map_view.invalidate_for_facing();
                }
            }
        }
        Err(error) => shell.report_failure(format!("map camera: {error}")),
    }
}

// ------------------------------------------------------------------ the UI

/// The four `RLF2` group kinds, in the order `GroupSelection::selected` uses.
pub const GROUP_NORMAL: GroupKind = GroupKind::Normal;
pub const GROUP_EVENT: GroupKind = GroupKind::Event;
pub const GROUP_CAMERA: GroupKind = GroupKind::Camera;
pub const GROUP_ZONE: GroupKind = GroupKind::Zone;

/// Set or clear one kind of a [`GroupSelection`]. `GroupSelection` exposes
/// `with` but no `without`, so a clear is rebuilt from the remaining kinds
/// rather than by reaching into its private array.
#[must_use]
pub fn toggle_group(selection: GroupSelection, kind: GroupKind, on: bool) -> GroupSelection {
    if on {
        return selection.with(kind);
    }
    let mut rebuilt = GroupSelection::none();
    for selected in selection.selected() {
        if selected != kind {
            rebuilt = rebuilt.with(selected);
        }
    }
    rebuilt
}

/// The script-visibility policies the inspector offers. `Script(n)` needs a
/// script number and is not offered until a caller names one.
pub const SCRIPT_VISIBILITY_CHOICES: [(ScriptVisibility, &str); 2] = [
    (ScriptVisibility::EntryScript, "Slot-2 script 0 (map entry)"),
    (ScriptVisibility::Ignore, "Authored FSS visibility only"),
];

pub const DISPLAY_CHOICES: [(DisplayMode, &str); 2] = [
    (DisplayMode::FourThree, "4:3"),
    (DisplayMode::SixteenNine, "16:9"),
];

/// The Maps viewing area. Drag orbits or turns the free-fly camera, the wheel
/// zooms or steps it, and double-click resets.
pub fn show(ui: &mut egui::Ui, state: &mut MapViewState, preview: Option<(egui::TextureId, &str)>) {
    let Some((id, label)) = preview else {
        ui.add_space(24.0);
        ui.heading("Maps");
        match state.state() {
            LoadState::Loading => {
                ui.label("Preparing the selected map archive on the loading service…");
            }
            LoadState::Failed | LoadState::Cancelled => {
                ui.label(state.message().unwrap_or("map preparation stopped"));
            }
            LoadState::Idle | LoadState::Ready => {
                ui.label(
                    "Choose a source in the header, then a map in the browser. The slot-3 scene \
                     chain is prepared through lycoris_render::map_scene and drawn by the scene \
                     pass; nothing is displayed until real data has been decoded.",
                );
            }
        }
        return;
    };
    ui.label(label);
    let target = CaptureTarget::default();
    let aspect = target.width as f32 / target.height as f32;
    let available = ui.available_size();
    let width = available.x.min(available.y * aspect).max(1.0);
    let size = egui::vec2(width, width / aspect);
    let response = ui.add(egui::Image::new((id, size)).sense(egui::Sense::click_and_drag()));
    let mut changed = false;
    let scroll = if response.hovered() {
        ui.input(|input| input.smooth_scroll_delta.y)
    } else {
        0.0
    };
    match state.preset().clone() {
        CameraPreset::Orbit => {
            if response.dragged() {
                let delta = response.drag_delta();
                state.orbit.yaw = (state.orbit.yaw - delta.x * 0.4).clamp(-180.0, 180.0);
                state.orbit.pitch = (state.orbit.pitch + delta.y * 0.4).clamp(-89.0, 89.0);
                changed = true;
            }
            if scroll != 0.0 {
                state.orbit.zoom = (state.orbit.zoom * (1.0 + scroll * 0.002)).clamp(0.1, 8.0);
                changed = true;
            }
            if response.double_clicked() {
                state.orbit = Camera::default();
                changed = true;
            }
            ui.small(
                "Orbit: drag turns, wheel zooms, double-click resets. Orthographic, fitted to \
                 the map's bounds.",
            );
        }
        CameraPreset::FreeFly => {
            if response.dragged() {
                let delta = response.drag_delta();
                state.free_fly.yaw = (state.free_fly.yaw - delta.x * 0.25).clamp(-180.0, 180.0);
                state.free_fly.pitch = (state.free_fly.pitch + delta.y * 0.25).clamp(-89.0, 89.0);
                changed = true;
            }
            if scroll != 0.0 {
                state.free_fly.step([0., 0., scroll * 0.02]);
                changed = true;
            }
            if response.double_clicked() {
                state.free_fly = FreeFly::default();
                changed = true;
            }
            if response.hovered() {
                let along = ui.input(|input| {
                    let axis = |negative: egui::Key, positive: egui::Key| -> f32 {
                        f32::from(input.key_down(positive)) - f32::from(input.key_down(negative))
                    };
                    [
                        axis(egui::Key::A, egui::Key::D),
                        axis(egui::Key::E, egui::Key::Q),
                        axis(egui::Key::S, egui::Key::W),
                    ]
                });
                if along != [0.; 3] {
                    state.free_fly.step(along);
                    changed = true;
                }
            }
            ui.small(
                "Free fly: drag turns, wheel moves forward, W/A/S/D and Q/E move, double-click \
                 resets. The engine's projection through view::GameCamera.",
            );
        }
        CameraPreset::Entry | CameraPreset::Authored(_) | CameraPreset::Console(_) => {
            ui.small(
                "A stored camera: its pose is the archive's, the map's stand table or the savestate's, so dragging \
                 would silently replace it. Choose Orbit or Free fly to move.",
            );
        }
    }
    if changed {
        state.touch_camera();
    }
}

// ------------------------------------------------------------ capture harness

/// One offscreen map capture, entirely stated by the caller.
pub struct CaptureRequest {
    pub game_path: PathBuf,
    pub map: u32,
    pub preset: CameraPreset,
    pub output: PathBuf,
    pub backends: wgpu::Backends,
    pub requested_backend: String,
    pub target: CaptureTarget,
    pub controls: EnvironmentControls,
    pub console_frames: PathBuf,
    pub orbit: Camera,
    pub scene_options: SceneOptions,
    pub ambient: Option<[f32; 4]>,

    pub ticks: Option<u32>,
}

#[allow(clippy::too_many_lines)]
pub fn capture(request: &CaptureRequest) -> Result<(), Box<dyn std::error::Error>> {
    use lycoris_formats::source::{DEFAULT_READ_LIMIT, open_source};
    request.target.validate()?;
    let source = open_source(&request.game_path, DEFAULT_READ_LIMIT)?;
    let revision = source.revision()?;
    let archive = catalog::map_archive(source.as_ref(), request.map, DEFAULT_READ_LIMIT as usize)?;
    source.validate_revision(&revision)?;
    let prepared = prepare(&archive, &request.controls, DEFAULT_READ_LIMIT as usize)?;
    println!(
        "Map {} ({}): {}",
        prepared.map,
        prepared.address,
        prepared.summary()
    );
    for row in &prepared.unsupported {
        println!("Map preparation: {row}");
    }
    match &prepared.ambient {
        Some(ambient) => println!("Map ambient: {}", ambient.summary()),
        None => println!("Map ambient: not decoded; the light manager keeps its constructed value"),
    }
    for schedule in &prepared.schedules {
        println!(
            "Day schedule script {}: {} bands, {}",
            schedule.script,
            schedule.bands.len(),
            schedule.selected_label()
        );
    }

    let mut state = MapViewState {
        controls: request.controls,
        orbit: request.orbit,
        console: {
            let (console, refusals) = load_console_cameras(&request.console_frames);
            for refusal in &refusals {
                println!("Console camera report: {refusal}");
            }
            console
        },
        ..MapViewState::default()
    };
    state.requested = Some(prepared.map);
    state.state = LoadState::Ready;
    let map = prepared.map;
    state.prepared = Some(Box::new(prepared));

    if let Some(prepared) = state.prepared.as_deref() {
        let mut animation = crate::map_workspace::MapAnimation::default();
        animation.attach(
            prepared,
            state.controls,
            crate::map_workspace::PlayScanLimits::default(),
        );
        state.animation = animation;
    }
    state.animation.ticks = request
        .ticks
        .unwrap_or_else(|| state.animation.settle_ticks());
    for note in state.animation.notes() {
        println!("Map animation: {note}");
    }
    if state.animation.ticks > 0 {
        state.apply_animation();
    }
    println!(
        "Map animation: background+0x718 counter {} (evaluated frame {}), {} opcode 0x45 play(s) from the map's own script 0, {} live play record(s)",
        state.animation.counter(),
        state
            .animation
            .evaluated_frame()
            .map_or_else(|| "none".to_owned(), |frame| format!("{frame}")),
        state.animation.plays().len(),
        state.animation.frames().len(),
    );
    for play in state.animation.plays() {
        println!(
            "Map animation play: {} {:?} {}..{} speed {} loops {:#06x} flags {:#06x} @ {:#x}",
            play.name_text(),
            play.source,
            play.start,
            play.end,
            play.speed,
            play.loops,
            play.flags,
            play.offset,
        );
    }
    for record in state.animation.frames() {
        let end = record.name.iter().position(|byte| *byte == 0).unwrap_or(16);
        println!(
            "Map animation record: node {} {} at frame {}",
            record.node,
            String::from_utf8_lossy(&record.name[..end]),
            record.frame,
        );
    }
    state
        .set_preset(request.preset.clone())
        .map_err(std::io::Error::other)?;
    if request.preset == CameraPreset::FreeFly {
        state.free_fly = FreeFly::default();
    }

    let descriptor = wgpu::InstanceDescriptor {
        backends: request.backends,
        ..wgpu::InstanceDescriptor::new_without_display_handle()
    };
    let compiler_policy = format!("{:?}", descriptor.backend_options.dx12.shader_compiler);
    let instance = wgpu::Instance::new(descriptor);
    let adapter = pollster::block_on(instance.request_adapter(&Default::default()))?;
    let (device, queue) = pollster::block_on(adapter.request_device(&Default::default()))?;
    let _ordered_alpha_admission = crate::scene_pass::ordered_alpha_admission::qualify(
        &adapter,
        &device,
        &queue,
        compiler_policy,
    );
    for format in [
        crate::scene_pass::COLOUR_FORMAT,
        crate::scene_pass::DEPTH_FORMAT,
    ] {
        if !adapter
            .get_texture_format_features(format)
            .flags
            .sample_count_supported(request.target.sample_count)
        {
            return Err(format!(
                "capture_sample_count_unsupported: {} does not support {}x MSAA on {format:?}; \
                 the M2 gate configuration is refused rather than reduced",
                adapter.get_info().name,
                request.target.sample_count
            )
            .into());
        }
    }
    let prepared = state
        .prepared()
        .ok_or("the prepared map disappeared before the scene was built")?;
    let (view, lights, notes) = build_scene(
        &_ordered_alpha_admission,
        prepared,
        request.target,
        request.scene_options,
        request.ambient,
        &[],
    )?;
    for note in &notes {
        println!("Map scene: {note}");
    }
    let camera =
        state.resolve_camera(view.scene().center(), view.scene().extent(), request.target)?;
    println!("Map camera: {}", camera.summary);

    let (facing, refusals) =
        crate::map_workspace::facing_hidden_nodes(prepared, camera.camera.as_ref());
    for refusal in &refusals {
        println!("Map scene: {refusal}");
    }
    let (view, lights) = if facing.is_empty() {
        (view, lights)
    } else {
        println!("Map scene: {}", crate::map_workspace::facing_note(&facing));
        let (view, lights, notes) = build_scene(
            &_ordered_alpha_admission,
            prepared,
            request.target,
            request.scene_options,
            request.ambient,
            &facing,
        )?;
        for note in &notes {
            println!("Map scene: {note}");
        }
        (view, lights)
    };
    println!(
        "Lighting stage: {} objects assembled a LIGHTSTATE with {} accepted rows in total; \
         {} submissions shaded, {} select the Lambert path through FPS +0x4E and active q8.y, {} kept their \
         stored colour",
        view.scene().stats.shaded_objects,
        view.scene().stats.light_rows,
        view.scene().stats.shaded_records,
        view.scene().stats.lit_records,
        view.scene().stats.unshaded_records,
    );

    let casters = view.scene().shadows.len();
    let shadows = match prepare_shadows(
        prepared,
        view.scene(),
        lights.as_ref(),
        camera.camera.as_ref(),
    ) {
        Ok(shadows) => shadows,
        Err(error) => {
            println!("Scene shadow: refused: {error}");
            MapShadows::none(casters)
        }
    };
    for diagnostic in &shadows.plan.diagnostics {
        println!("Scene shadow: {diagnostic}");
    }
    for branch in &shadows.branches {
        println!("Scene shadow branch: {branch}");
    }
    for draw in &shadows.plan.draws {
        println!(
            "Scene shadow volume: caster node {}, manager light {}, plane {:?}, rgb {:?}, alpha {}, {} volume vertices",
            draw.caster_node,
            draw.light_index,
            draw.plane,
            draw.rgb,
            draw.alpha,
            draw.vertices.len(),
        );
    }
    let volumes = view.render_scene_shadows_frame(
        &device,
        &queue,
        &crate::geometry_view::FrameRequest {
            projected: &[],
            clip: camera.clip,
            view: camera.view,
            viewport: camera.viewport,
            background: clear_colour(request.controls.background),
            shadows: &[],
            camera: camera.camera.as_ref(),
            focus: None,
            shadow_clip: None,
        },
        &shadows.plan,
        SCENE_COUNTER_SETUP,
    )?;
    println!(
        "Scene shadow pass (map-terrain planes): {}; {volumes} batches at the resolve point",
        shadows.summary(casters)
    );
    let (resolve_at, submissions) = view.scene().resolve_point();
    println!(
        "Scene pass: {} paint items, {} depth-writing, {} second passes, {} distinct pipelines, \
         {} triangles rejected by the near-plane stage, {} hidden at spawn; shadow resolve point \
         {resolve_at:?} of {submissions}, receivers {:?}, buckets {:?}",
        view.scene().stats.items,
        view.scene().stats.depth_writing,
        view.scene().stats.second_passes,
        view.scene().stats.distinct_pipelines,
        view.scene().rejected_triangles(),
        view.scene().stats.hidden_at_spawn,
        view.scene().receivers,
        view.scene().bucket_counts(),
    );
    // The per-node draw dump: which nodes of the archive the frame just drawn
    // put on the screen, which it did not, and the single engine rule that
    // explains each absence. Written only when a path is named, so no committed
    // capture gains a file.
    if let Some(dump) = std::env::var_os("LYCORIS_MAP_NODE_DUMP") {
        let census = node_census(prepared)?;
        let rows = node_draw_rows(prepared, &census, &view.scene().draw_outcomes());
        let context = format!(
            "map {} at camera {} ({}); {} paint items, {} triangles rejected by the near-plane \
             stage",
            request.map,
            request.preset.name(),
            camera.summary,
            view.scene().stats.items,
            view.scene().rejected_triangles(),
        );
        let path = PathBuf::from(dump);
        write_node_dump(&path, prepared, &context, &rows)?;
        let absent = rows.iter().filter(|row| row.absent.is_some()).count();
        println!(
            "Node draw dump: {} node(s), {absent} drawing nothing, written to {}",
            rows.len(),
            path.display()
        );
    }
    view.export_png(&device, &queue, &request.output)?;
    let report = capture_report(
        request,
        &adapter,
        source.as_ref(),
        &revision,
        prepared,
        &view,
        &camera,
        map,
        &shadows,
        volumes,
    )?;
    let report_path = request.output.with_extension("capture.json");
    report.save(&report_path)?;
    println!(
        "Capture report: {} ({}, sha256 {})",
        report_path.display(),
        if report.gate_eligible() {
            "gate-eligible"
        } else {
            "not gate-eligible"
        },
        report.png_sha256
    );
    device.poll(wgpu::PollType::wait_indefinitely())?;
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn capture_report(
    request: &CaptureRequest,
    adapter: &wgpu::Adapter,
    source: &dyn lycoris_formats::source::AssetSource,
    revision: &lycoris_formats::revision::SourceRevision,
    prepared: &PreparedMap,
    view: &GeometryView,
    camera: &ResolvedCamera,
    map: u32,
    shadows: &MapShadows,
    volumes: usize,
) -> Result<lycoris_validation::capture::CaptureReport, Box<dyn std::error::Error>> {
    use lycoris_validation::capture;
    let png = std::fs::read(&request.output)?;
    let info = adapter.get_info();
    let seconds = capture::now_unix_seconds()?;
    let mut facts = view.scene_facts_with_shadows(
        SceneKind::Map,
        prepared.address.clone(),
        volumes,
        shadows.unselected,
    );
    facts.game_projection = camera.game_projection;
    facts.game_near_plane = camera.camera.is_some();
    let graphics = crate::effects_report::GraphicsFacts {
        requested_backend: request.requested_backend.clone(),
        actual_backend: format!("{:?}", info.backend),
        adapter: info.name.clone(),
        requested_samples: request.target.sample_count,
        obtained_samples: request.target.sample_count,
        surface_format: format!("{:?}", crate::scene_pass::COLOUR_FORMAT),
        offscreen_size: [request.target.width, request.target.height],
    };
    let mut reduced_effects: Vec<String> = crate::effects_report::report(&graphics, Some(&facts))
        .into_iter()
        .map(|entry| format!("{}: {}", entry.code, entry.summary))
        .collect();
    for reference in view.scene().unresolved_materials() {
        reduced_effects.push(format!("materials.unresolved: {}", reference.summary()));
    }
    Ok(capture::CaptureReport {
        schema: capture::CAPTURE_SCHEMA.to_owned(),
        backend: format!("{:?}", info.backend),
        adapter: info.name.clone(),
        driver: (!info.driver.is_empty()).then(|| {
            format!("{} {}", info.driver, info.driver_info)
                .trim()
                .to_owned()
        }),
        width: request.target.width,
        height: request.target.height,
        sample_count: request.target.sample_count,
        source: request.game_path.display().to_string(),
        source_revision_sha256: capture::provenance_sha256(revision)?,
        build: lycoris_formats::build::identify(source)?.build,
        model: prepared.address.clone(),
        model_package_sha256: lycoris_core::sha256::Sha256::digest_hex(&prepared.scene),
        // The orbit is recorded whatever the preset is, because the schema's
        // camera is the inspection orbit; the preset that actually produced
        // the picture is named in the notes below.
        camera: capture::CaptureCamera {
            yaw: request.orbit.yaw,
            pitch: request.orbit.pitch,
            zoom: request.orbit.zoom,
        },
        timestamp_unix_seconds: seconds,
        timestamp_utc: capture::rfc3339_utc(seconds),
        png_path: request.output.display().to_string(),
        png_bytes: png.len() as u64,
        png_sha256: lycoris_core::sha256::Sha256::digest_hex(&png),
        reduced_effects,
        notes: vec![
            format!(
                "Backend selection: requested {}; created {:?} on {}.",
                request.requested_backend, info.backend, info.name
            ),
            format!(
                "Map {map} (disk {}) prepared through lycoris_render::map_scene::prepare_archive: {}.",
                prepared.disk,
                prepared.summary()
            ),
            format!(
                "Camera preset {}: {}.",
                request.preset.name(),
                camera.summary
            ),
            format!(
                "Environment: day frame {}, groups {:?}, script visibility {:?}, background {:?}, display {:?}, zone 0.",
                prepared.controls.day_frame,
                prepared.controls.groups.selected(),
                prepared.controls.script_visibility,
                prepared.controls.background.rgb,
                prepared.controls.display,
            ),
            format!(
                "Letterbox viewport {:?} inside the {}x{} target; the projection is never scaled to fill a wider widget.",
                camera.viewport, request.target.width, request.target.height
            ),
            format!(
                "Ambient: {}.",
                prepared.ambient.as_ref().map_or_else(
                    || "not decoded; the light manager keeps its constructed quadword".to_owned(),
                    MapAmbient::summary
                )
            ),
            format!(
                "Scene: {} paint items, {} depth-writing, {} second passes, {} shadow-branch submissions retained and excluded, {} distinct pipelines, {} triangles rejected by the CPU near-plane stage, {} nodes hidden at spawn.",
                view.scene().stats.items,
                view.scene().stats.depth_writing,
                view.scene().stats.second_passes,
                view.scene().stats.shadow_items,
                view.scene().stats.distinct_pipelines,
                view.scene().rejected_triangles(),
                view.scene().stats.hidden_at_spawn,
            ),
            format!(
                "Near-plane stage: {} with near_z {} and screen scales {:?}; depth key eye {:?}.",
                crate::scene_pass::clip_policy(camera.camera.as_ref()).label(),
                crate::scene_pass::clip_policy(camera.camera.as_ref()).near_z(),
                camera.camera.as_ref().map(GameCamera::screen_scales),
                camera.camera.as_ref().map(crate::scene_pass::camera_eye),
            ),
            format!(
                "Scene shadow pass (map-terrain planes, get height): {}; {volumes} counter/stencil/resolve batches inserted at the shadow resolve point.",
                shadows.summary(view.scene().shadows.len())
            ),
        ],
    })
}

// -------------------------------------------------- the per-node draw report

/// `(node index, decoded name)` for a `map_scene` hidden-node list.
fn named_nodes(nodes: &[map_scene::HiddenNode]) -> Vec<(u32, Option<String>)> {
    nodes
        .iter()
        .map(|node| (node.node_index, node.name.clone()))
        .collect()
}

/// One node of one placement, and what the frame that was just drawn did with
/// it: the completeness answer to "which nodes are absent, and why".
///
/// Every field is measured, never asserted. `submissions`/`triangles` come from
/// the paint list `map_scene::prepare` built, `kept_triangles` from
/// `near_clip`'s own per-record `kept_indices` on the camera the picture used
/// ([`crate::scene_pass::ScenePass::draw_outcomes`]), and `absent` names the
/// single reason a node produced no drawn triangle.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NodeDrawRow {
    pub tree_index: usize,
    pub node_index: u32,
    pub name: Option<String>,
    /// Draw items this node contributed to the submitted paint list.
    pub submissions: usize,
    /// Triangles those items carry before the near-plane stage.
    pub triangles: u32,
    /// Triangles that survived the near-plane stage at this camera.
    pub kept_triangles: usize,

    pub zone_node: bool,
    /// Why this node draws nothing, or `None` when it draws.
    pub absent: Option<&'static str>,
}

/// The names [`NodeDrawRow::absent`] uses. Each is a distinct engine rule.
pub const ABSENT_HIDDEN_AT_SPAWN: &str = "hidden at spawn (FSS +0x1C bit 3 with +0x20 < 0.5)";
pub const ABSENT_HIDDEN_BY_SCRIPT: &str =
    "hidden by the slot-2 script's set bg visibility (set visibility)";
pub const ABSENT_HIDDEN_BY_ZONE: &str =
    "hidden by change bg zone's Zone-name rule for the selected zone";
pub const ABSENT_NO_RECORDS: &str = "no drawable record: the node is not an FSS polygon object (camera, light, target, RLF, \
     particle or empty)";
pub const ABSENT_NEAR_PLANE: &str = "every triangle rejected by near_clip::EngineFrustum at this camera: nearer than camera+0x298 or outside a clip matrix band, so the node is off screen rather than missing";

/// Join the prepared map's node census with the frame's own near-plane
/// outcomes, one row per `(tree, node)` in tree/node order.
///
/// `outcomes` is [`crate::scene_pass::ScenePass::draw_outcomes`] from the pass
/// that just drew: `model_index` is the placement's, so a scene holding only
/// the map (which is what `--map` builds) attributes every submission.
#[must_use]
pub fn node_draw_rows(
    prepared: &PreparedMap,
    nodes: &[(usize, u32, Option<String>)],
    outcomes: &[crate::scene_pass::DrawOutcome],
) -> Vec<NodeDrawRow> {
    let mut rows = Vec::new();
    for &(tree_index, node_index, ref name) in nodes {
        let placement = prepared
            .placements
            .iter()
            .find(|placement| placement.tree_index == tree_index);
        let model_index = placement.map_or(MAP_MODEL_INDEX, |placement| placement.model_index);
        let (mut submissions, mut triangles, mut kept) = (0usize, 0u32, 0usize);
        for &(model, node, _, count, kept_count) in outcomes {
            if model == model_index && node == node_index {
                submissions += 1;
                triangles = triangles.saturating_add(count);
                kept += kept_count;
            }
        }
        let named =
            |list: &[(u32, Option<String>)]| list.iter().any(|(node, _)| *node == node_index);
        let absent = if placement.is_some_and(|p| named(&p.hidden_at_spawn_named)) {
            Some(ABSENT_HIDDEN_AT_SPAWN)
        } else if placement.is_some_and(|p| named(&p.hidden_by_script_named)) {
            Some(ABSENT_HIDDEN_BY_SCRIPT)
        } else if placement.is_some_and(|p| named(&p.hidden_by_zone_named)) {
            Some(ABSENT_HIDDEN_BY_ZONE)
        } else if submissions == 0 {
            Some(ABSENT_NO_RECORDS)
        } else if kept == 0 {
            Some(ABSENT_NEAR_PLANE)
        } else {
            None
        };
        rows.push(NodeDrawRow {
            tree_index,
            node_index,
            name: name.clone(),
            submissions,
            triangles,
            kept_triangles: kept,
            zone_node: placement.is_some_and(|p| named(&p.zone_named)),
            absent,
        });
    }
    rows
}

/// Every `(tree, node, name)` of a prepared map's slot-3 chain, in tree order
/// then node order, including the nodes that draw nothing.
///
/// The census is the FSS node array itself, not the paint list, because a node
/// that is absent from the picture is exactly what the dump has to name.
pub fn node_census(prepared: &PreparedMap) -> io::Result<Vec<(usize, u32, Option<String>)>> {
    let segments = chain::segments(&prepared.scene, NODE_LIMIT)?;
    let mut census = Vec::new();
    for placement in &prepared.placements {
        let segment = segments
            .get(placement.segment_index)
            .ok_or_else(|| other("placement segment index outside the slot-3 chain"))?;
        let tree = ssf::parse(segment, NODE_LIMIT, NODE_LIMIT)?;
        for (index, node) in tree.nodes.iter().enumerate() {
            let name = node.name.and_then(|raw| {
                let end = raw.iter().position(|byte| *byte == 0).unwrap_or(raw.len());
                std::str::from_utf8(raw.get(..end).unwrap_or_default())
                    .ok()
                    .map(str::to_owned)
            });
            census.push((
                placement.tree_index,
                u32::try_from(index).map_err(other)?,
                name,
            ));
        }
    }
    Ok(census)
}

/// Write a per-node draw dump as JSON. `context` is written verbatim into the
/// report so a dump names the camera and the run that produced it.
pub fn write_node_dump(
    path: &Path,
    prepared: &PreparedMap,
    context: &str,
    rows: &[NodeDrawRow],
) -> io::Result<()> {
    let escape = |text: &str| {
        text.chars()
            .flat_map(|c| match c {
                '"' => vec!['\\', '"'],
                '\\' => vec!['\\', '\\'],
                c if (c as u32) < 0x20 || (c as u32) > 0x7e => {
                    format!("\\u{:04x}", c as u32).chars().collect()
                }
                c => vec![c],
            })
            .collect::<String>()
    };
    let mut text = String::new();
    text.push_str("{\n  \"schema\": \"lycoris.map-node-draw.v1\",\n");
    text.push_str(&format!("  \"map\": {},\n", prepared.map));
    text.push_str(&format!("  \"disk\": {},\n", prepared.disk));
    text.push_str(&format!(
        "  \"address\": \"{}\",\n",
        escape(&prepared.address)
    ));
    text.push_str(&format!("  \"context\": \"{}\",\n", escape(context)));
    text.push_str(&format!(
        "  \"zone_nodes\": {},\n",
        prepared.report.zone_nodes
    ));
    text.push_str("  \"nodes\": [\n");
    for (index, row) in rows.iter().enumerate() {
        text.push_str(&format!(
            "    {{\"tree\": {}, \"node\": {}, \"name\": {}, \"submissions\": {}, \
             \"triangles\": {}, \"kept_triangles\": {}, \"zone_node\": {}, \"absent\": {}}}{}\n",
            row.tree_index,
            row.node_index,
            match &row.name {
                Some(name) => format!("\"{}\"", escape(name)),
                None => "null".to_owned(),
            },
            row.submissions,
            row.triangles,
            row.kept_triangles,
            row.zone_node,
            match row.absent {
                Some(reason) => format!("\"{}\"", escape(reason)),
                None => "null".to_owned(),
            },
            if index + 1 == rows.len() { "" } else { "," },
        ));
    }
    text.push_str("  ]\n}\n");
    std::fs::write(path, text)
}

#[cfg(test)]
#[path = "../tests/unit/map_view/tests.rs"]
mod tests;
