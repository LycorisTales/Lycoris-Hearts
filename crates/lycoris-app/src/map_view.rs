use crate::{
    geometry_view::{CaptureTarget, GeometryView},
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
    view::{DisplayMode, GameCamera, ScreenPlacement},
};
use std::{
    io,
    path::{Path, PathBuf},
};

/// No captured camera reports are loaded unless a directory is supplied.
pub const DEFAULT_CONSOLE_FRAMES: &str = "";

/// The map scene's node/segment budget, the value every other map reader here
/// already uses.
pub const NODE_LIMIT: usize = 65536;

/// The `model_index` a background map is drawn at. See [`map_package`].
pub const MAP_MODEL_INDEX: u32 = 0;

pub fn other(message: impl ToString) -> io::Error {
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
    /// Immutable per-picture environment frames. Viewer clock controls leave this None.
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
    /// The captured horizontal screen scale, for checking the recomputation.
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
    /// The captured-frame preset with this stem.
    Console(String),
}

impl CameraPreset {
    /// The command-line spelling: `orbit`, `free-fly`, `authored:N`,
    /// `console:<stem>`. A bare stem is a captured preset and a bare number an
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
    /// horizontal screen scale for the sideways branch, and the report reads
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
    /// Immutable ambient/fog/schedule bindings kept across world-clock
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
    /// The nodes that turn to the camera every Run.
    pub billboards: lycoris_render::map_pose::MapBillboards,
    /// `map_scene::prepare`'s own counts, unchanged.
    pub report: map_scene::MapSceneReport,
    /// Why the scene pass cannot submit this chain, when it cannot. `None`
    /// means the GPU path accepts it.
    pub blocked: Option<String>,
    /// Anything the preparation could not answer, named rather than dropped.
    pub unsupported: Vec<String>,
    /// The first tree as the object visibility writers read it, attach seeds
    /// included; `None` when the chain has no tree or it could not be read.
    pub object_visibility: Option<lycoris_session_assets::PreparedVisibilityTree>,
}

/// One picture's object visibility rows on the map's first tree.
#[derive(Debug, Clone)]
pub struct ObjectVisibilityFrame {
    pub tree_offset: usize,
    pub nodes: usize,
    pub rows: Vec<lycoris_engine::background::ObjectVisibilityRow>,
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

    /// The live hide list: the entry script's hides, every object whose bit
    /// 0x40 decides and is set, and the zone change's no-render bits.
    #[must_use]
    pub fn live_hidden_nodes(
        &self,
        visibility: &lycoris_engine::background::BackgroundVisibility,
        frame: Option<&ObjectVisibilityFrame>,
    ) -> Vec<(usize, u32)> {
        compose_live_hidden_nodes(
            &self.placements,
            self.script_hidden_nodes(),
            visibility,
            frame,
        )
    }

    /// The rows slot 0's object visibility gives this map's first tree for a
    /// picture, with the sampled pose's visibility and parent links and the
    /// background manager's rates. `None` when nothing differs from the file
    /// and the animation.
    pub fn object_visibility_frame(
        &self,
        state: &lycoris_engine::background::ObjectVisibility,
        pose: Option<&lycoris_render::pose::ScenePose>,
        rates: &[lycoris_engine::world::map_display::ObjectRate],
    ) -> io::Result<Option<ObjectVisibilityFrame>> {
        let Some(prepared) = &self.object_visibility else {
            return Ok(None);
        };
        let tree = prepared.tree();
        let rated = rates.iter().any(|rate| rate.visibility.is_some());
        if tree.quiet(state, self.map) && !rated {
            return Ok(None);
        }
        let count = prepared.nodes();
        let mut inputs = lycoris_engine::background::VisibilityInputs::default();
        if let Some(pose) = pose.filter(|pose| pose.applies_to(prepared.tree_offset())) {
            let nodes = count.min(pose.node_count());
            inputs.sampled.try_reserve_exact(nodes).map_err(other)?;
            inputs.links.try_reserve_exact(nodes).map_err(other)?;
            for index in 0..nodes {
                let node = pose.node(index);
                inputs.sampled.push(node.visibility);
                let link = node.link_parent.map(u32::try_from).and_then(Result::ok);
                inputs.links.push(link);
            }
        }
        if rated {
            inputs.rates.try_reserve_exact(count).map_err(other)?;
            inputs.rates.resize(count, None);
            for rate in rates {
                if let Some(slot) = inputs.rates.get_mut(rate.node) {
                    *slot = rate.visibility;
                }
            }
        }
        let mut rows = Vec::new();
        tree.resolve(&inputs, state, self.map, &mut rows)?;
        Ok(Some(ObjectVisibilityFrame {
            tree_offset: prepared.tree_offset(),
            nodes: count,
            rows,
        }))
    }

    /// The map's pose with a frame's object visibility rows applied, so a
    /// write can show an object the file hides at spawn. A map with no
    /// sampled pose takes them on its stored pose.
    pub fn pose_with_object_visibility(
        &self,
        frame: &ObjectVisibilityFrame,
        pose: Option<std::sync::Arc<lycoris_render::map_pose::MapPose>>,
        stored: Option<std::sync::Arc<lycoris_render::pose::ScenePose>>,
    ) -> io::Result<(
        Option<std::sync::Arc<lycoris_render::map_pose::MapPose>>,
        Option<std::sync::Arc<lycoris_render::pose::ScenePose>>,
    )> {
        match pose {
            Some(sampled) => {
                let mut posed = (*sampled).clone();
                if posed.pose.apply_object_visibility(
                    frame.tree_offset,
                    frame.nodes,
                    &frame.rows,
                )? {
                    Ok((Some(std::sync::Arc::new(posed)), stored))
                } else {
                    Ok((Some(sampled), stored))
                }
            }
            None => {
                let mut posed = stored.as_deref().cloned().unwrap_or_default();
                if posed.apply_object_visibility(frame.tree_offset, frame.nodes, &frame.rows)? {
                    Ok((None, Some(std::sync::Arc::new(posed))))
                } else {
                    Ok((None, stored))
                }
            }
        }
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
    initial: Vec<(usize, u32)>,
    visibility: &lycoris_engine::background::BackgroundVisibility,
    frame: Option<&ObjectVisibilityFrame>,
) -> Vec<(usize, u32)> {
    use std::collections::BTreeSet;

    let mut hidden: BTreeSet<(usize, u32)> = initial.into_iter().collect();
    // Bit 0x40 of the first tree's objects; a gated renderer draws by its
    // inherited visibility instead, through the pose.
    let rows = frame.map_or(&[][..], |frame| frame.rows.as_slice());
    for (node, row) in rows.iter().enumerate() {
        if row.hidden_40 && !row.gated_renderer {
            hidden.insert((0, node as u32));
        }
    }
    // A zone change sets a "Zone" object's no-render bit while that write is
    // later than the slot's display write. It only adds: the writers above
    // own bit 0x40, which a clear bit 0 does not undo. When the display write
    // hid the map and a later zone shows objects, the map is drawn per
    // object: every object keeps its own bit 0 (from its class, or from the
    // zone change for "Zone" names).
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

/// A background hide hid the slot and a later zone change showed at least
/// one "Zone" object again. Otherwise the whole-map display answer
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
    /// **Capacity**-based, like the session's own byte accounting:
    /// `clear()` releases nothing, so a figure
    /// built from lengths would understate a kept buffer. The two decoded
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
            + self.object_visibility.as_ref().map_or(
                0,
                lycoris_session_assets::PreparedVisibilityTree::retained_bytes,
            )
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

    let animation = archive.decode_animation(limit)?;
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

    let billboards = match lycoris_render::map_pose::MapBillboards::read(&bytes, NODE_LIMIT) {
        Ok(billboards) => billboards,
        Err(error) => {
            unsupported.push(format!("map billboards: {error}"));
            lycoris_render::map_pose::MapBillboards::default()
        }
    };

    let terrain_data = archive.decode_attachment(map_scene::TERRAIN_SLOT, limit)?;
    let tree = lycoris_session_assets::visibility_tree(&bytes, terrain_data.as_deref());
    let object_visibility = tree.unwrap_or_else(|error| {
        unsupported.push(format!("object visibility tree: {error}"));
        None
    });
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
        billboards,
        report: scene.report,
        blocked,
        unsupported,
        object_visibility,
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
        // `evaluate_tree`'s own node test, so the pair this names is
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

// ---------------------------------------------- captured-frame camera reports

/// Read every `<stem>.camera.json` in `directory` that names a map id.
///
/// Missing directory is not an error: the captured frames are optional, so a
/// run without them simply offers no captured presets and says so. A file
/// that does not carry the fields is skipped with its name.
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
/// groups bound to scene objects is what the game paints before the shadow
/// resolve. Lights are the map's own authored `TGIL` records, and the ambient
/// is the engine state `lycoris_render::ambient` decoded for this day frame.
///
/// The bindings come back with the view: [`prepare_shadows`] runs the manager
/// walk again per caster and must see exactly the lights the records were
/// shaded with, not a second decode of the same package.
pub fn build_scene(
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
    // here: `scene_pass::content_key` keys kept content on this list, and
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
                "lighting: LYCORIS_LIGHT_RATE=off; lights keep authored intensity".to_owned(),
            );
        } else if let Some(rates) = rates.or(prepared.live_lights.as_ref()) {
            match bindings.apply_live_light_rates(rates.clone()) {
                Ok(rows) => notes.extend(rows),
                Err(error) => notes.push(format!(
                    "lighting: live light rate for {} not applied ({error}); lights keep authored intensity",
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

/// Keep the shadow plane's branch facts without formatting a string per volume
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
    pub hidden_nodes: Vec<(usize, u32)>,
    pub plan: crate::shadow_pass::SceneShadowPlan,

    pub branches: Vec<ShadowBranch>,
    /// True when a plane came from the sideways branch, whose displacement
    /// divides by the camera's horizontal screen scale, so the plan has to be
    /// prepared again when the camera moves. The flat branch's two height
    /// queries do not, so an all-flat scene keeps its plan.
    pub camera_dependent: bool,
    /// `MapTerrain::bind`'s `(attached, total)` `RLF2` group counts.
    pub attached_groups: (usize, usize),
    /// Kept casters whose light selection produced no surviving row.
    pub unselected: usize,
}

impl MapShadows {
    /// No shadow pass ran: every kept caster is unselected, which is what
    /// the reduced-effects report reads as `shadows.pending`.
    #[must_use]
    pub fn none(casters: usize) -> Self {
        Self {
            plan: crate::shadow_pass::SceneShadowPlan::default(),
            branches: Vec::new(),
            camera_dependent: false,
            hidden_nodes: Vec::new(),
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
/// destination alpha test, and `LYCORIS_SHADOW_PRIME = draw` primes seven.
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
    prepare_visible_shadows(&[], prepared, scene, lights, camera)
}

pub(crate) fn prepare_visible_shadows(
    hidden: &[(usize, u32)],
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
    let result = prepare_shadows_inner(prepared, scene, lights, camera, hidden).map(|mut plan| {
        plan.hidden_nodes.extend_from_slice(hidden);
        plan
    });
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
    hidden: &[(usize, u32)],
) -> io::Result<MapShadows> {
    use crate::shadow_pass::{MapTerrain, SceneShadowPlan};
    let mut shadows = MapShadows {
        plan: SceneShadowPlan::default(),
        branches: Vec::new(),
        camera_dependent: false,
        hidden_nodes: Vec::new(),
        attached_groups: (0, 0),
        unselected: scene.shadows.len(),
    };
    let casters = scene.shadows.len();

    let bound = prepared
        .terrain_data
        .as_ref()
        .ok_or_else(|| {
            other(format!(
                "map {} has no slot {} RLF2 chain for get height",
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
            shadows
                .plan
                .diagnostics
                .push(format!("{error}; map has no caster, no plane needed"));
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
    let trees: Vec<_> = segments
        .iter()
        .enumerate()
        .filter_map(|(i, s)| (s.magic == *b"FSS\0").then_some(i))
        .collect();
    prepare_bound_shadows(scene, lights, camera, &mut terrain, |caster| {
        if caster.model_index != MAP_MODEL_INDEX {
            return false;
        }
        let Some(link) = caster.attachment else {
            return false;
        };
        let Some(tree) = trees.iter().position(|&i| i == link.tree_segment) else {
            return false;
        };
        let Some(node) = caster
            .parameters
            .and_then(|p| u32::try_from(p.caster_node).ok())
        else {
            return false;
        };
        hidden.binary_search(&(tree, node)).is_ok()
    })
}

fn prepare_bound_shadows(
    scene: &crate::scene_pass::ScenePass,
    lights: Option<&crate::materials::LightBindings>,
    camera: Option<&GameCamera>,
    terrain: &mut crate::shadow_pass::MapTerrain<'_, '_>,
    rejected: impl Fn(&crate::scene_pass::RetainedShadow) -> bool,
) -> io::Result<MapShadows> {
    use crate::shadow_pass::{
        ScenePlaneSource, SceneShadowPlan, prepare_scene_shadows_with_shared,
    };
    let casters = scene.shadows.len();
    let mut shadows = MapShadows {
        plan: SceneShadowPlan::default(),
        branches: Vec::new(),
        camera_dependent: false,
        hidden_nodes: Vec::new(),
        attached_groups: (terrain.attached, terrain.groups),
        unselected: casters,
    };
    if casters == 0 {
        shadows.plan.diagnostics.try_reserve(1).map_err(other)?;
        shadows.plan.diagnostics.push(format!(
            "this map archive places no shadow volume object: 0 of its submissions take the tree's shadow branch, so the height interface is bound ({} of {} RLF2 groups attached) and no volume is prepared",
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
        if rejected(caster) {
            continue;
        }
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
                    .ok_or_else(|| other("caster has no bounding-sphere centre"))?;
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
        // `scene.shadows`: that is what keys the kept volume buffers and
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
pub const ABSENT_NEAR_PLANE: &str = "every triangle rejected by near_clip::EngineFrustum at this camera: nearer than the camera's near plane or outside a clip matrix band, so the node is off screen rather than missing";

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
