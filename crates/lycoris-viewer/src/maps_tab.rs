//! The viewer's Maps workspace: its view state, the offscreen scene it draws
//! into an egui texture, the inspector panel and the `--map` capture harness.
//! The map preparation they drive is shared with the game in `map_view`.

use crate::map_view::*;
use crate::{
    catalog,
    effects_report::{SceneFacts, SceneKind},
    geometry_view::{Camera, CaptureTarget, GeometryView},
    scene_pass::SceneOptions,
};
use egui_wgpu::wgpu;
use lycoris_assets::camera::CameraProjectionState;
use lycoris_render::{
    ambient::MapAmbient,
    view::{self, GameCamera, ScreenPlacement},
};
use std::{
    io,
    path::{Path, PathBuf},
};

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
