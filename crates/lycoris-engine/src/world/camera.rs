use crate::camera_runtime::{
    AuthoredLens, CameraDiagnostic, CameraFrame, CameraLens, CameraRequest, CameraSystem,
    CapturedObject, DisplayMode, MatrixRows, MoveRecord, PosePair, SceneObject, TickInput,
    WIDESCREEN_CONFIG_BIT,
};
use crate::placement::Vector3;

pub const DEFAULT_SCREEN: [i16; 2] = [576, 416];

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct DisplayOption {
    pub config_byte: u8,
}

impl DisplayOption {
    /// The byte every 4:3 software-renderer savestate holds.
    pub const DEFAULT: Self = Self { config_byte: 0x01 };

    /// Wrap a byte read out of a savestate's configuration block.
    #[must_use]
    pub fn from_config_byte(config_byte: u8) -> Self {
        Self { config_byte }
    }

    #[must_use]
    pub fn from_policy(widescreen: bool) -> Self {
        Self {
            config_byte: Self::DEFAULT.display_mode_of(widescreen).config_byte(0x01),
        }
    }

    fn display_mode_of(self, widescreen: bool) -> DisplayMode {
        if widescreen {
            DisplayMode::SixteenNine
        } else {
            DisplayMode::FourThree
        }
    }

    /// Bit 1 of the byte.
    #[must_use]
    pub fn widescreen(self) -> bool {
        self.config_byte & WIDESCREEN_CONFIG_BIT != 0
    }

    #[must_use]
    pub fn display_mode(self) -> DisplayMode {
        DisplayMode::from_config_byte(self.config_byte)
    }

    #[must_use]
    pub fn overlay_horizontal_scale(self) -> f32 {
        self.display_mode().overlay_horizontal_scale()
    }

    #[must_use]
    pub fn with_wide_display(self, on: bool) -> Self {
        Self {
            config_byte: self.display_mode_of(on).config_byte(self.config_byte),
        }
    }
}

impl Default for DisplayOption {
    fn default() -> Self {
        Self::DEFAULT
    }
}

/// Counters a report prints beside the camera results.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct CameraStats {
    /// `CameraSystem::run` calls that produced a frame.
    pub frames: u64,
    /// `CameraRequest`s applied.
    pub requests_applied: u64,
    /// `CameraRequest`s reported instead of applied.
    pub requests_reported: u64,
    /// Ticks the mode byte was 3 (rail) or 2 (animation) and the provider
    /// answered a pose.
    pub rail_poses: u64,
    pub animation_poses: u64,

    pub rail_rounds: u64,
    /// Solves that hit [`crate::camera_rail::RAIL_MAX_ROUNDS`], this port's one
    /// stand-in for the engine's unbounded loop.
    pub rail_rounds_exhausted: u64,
    /// Ticks the armed capture had a live source in the actor store.
    pub capture_resolutions: u64,

    pub lens_bound: u64,

    pub lens_unbound: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct SceneCameraName {
    pub selector: u8,

    pub cut: u32,

    pub target: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct BoundSceneLens {
    pub name: SceneCameraName,
    pub lens: AuthoredLens,
    /// The Run the binding happened on, as the world's tick counter reads it.
    pub tick: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct CameraCut {
    pub tick: u64,
    pub name: SceneCameraName,

    pub bound: bool,
    /// The frame `CameraSystem::run` produced on that same Run.
    pub frame: CameraFrame,
}

/// How many [`CameraCut`] rows a session keeps. A shot change is rare — 500/13
/// has under twenty in 1600 Runs — so this bound is never reached in practice
/// and exists only so a pathological script cannot grow the session without
/// limit.
pub const MAX_CAMERA_CUTS: usize = 256;

pub trait CameraSceneSource {
    fn object(&mut self, name: SceneCameraName) -> Option<[f32; 3]>;
    /// Current local SSF channels, after native selection clears the node's
    /// original hierarchy parent. Position-only sources leave the basis open.
    fn local_object(&mut self, _: SceneCameraName) -> Option<SceneObject> {
        None
    }
    /// The same node's authored projection payload.
    fn lens(&mut self, name: SceneCameraName) -> Option<AuthoredLens>;
    /// The background SAF controllers bound to the node, as GetAllFrameNumber
    /// each (empty when unbound); `None` when the source cannot answer.
    fn animation_spans(&mut self, _: SceneCameraName) -> Option<Vec<f32>> {
        None
    }
    /// What SelectCamera's or SetCameraTarget's SetOneValue (27A354/27A154)
    /// stores into the node at the source's frame, right after clearing the
    /// SAF's +0x6A, so every bound entry, from the controller's own fields
    /// as `controller` holds them. `Ok(None)` when no entry or no
    /// background SAF is there to apply.
    fn animation_values(
        &mut self,
        _: SceneCameraName,
        _controller: crate::camera_runtime::SafControllerFields,
    ) -> std::io::Result<Option<crate::camera_runtime::AnimationValues>> {
        Ok(None)
    }
    /// What BackGroundProcess's SetValues (2721F8) stores into the node at
    /// the map frame: the tracks without the script-only flag, from the
    /// controller's fields as that pass found them.
    fn background_values(
        &mut self,
        _: SceneCameraName,
        _controller: crate::camera_runtime::SafControllerFields,
    ) -> std::io::Result<Option<crate::camera_runtime::AnimationValues>> {
        Ok(None)
    }
    /// The camera node's authored CTargetObject +0x210 (its record's target
    /// node) as it is now; `None` when the source cannot answer.
    fn authored_look(&mut self, _: SceneCameraName) -> Option<AuthoredLook> {
        None
    }
}

/// A camera record's +0x210 as CreateTree leaves it (23BD08..23BD10).
#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub enum AuthoredLook {
    /// The record's target is 0, so +0x210 stays the constructor's 0.
    Zero,
    /// The record's target node: the name GetCameraTargetObject 27A790 would
    /// find it by, if any, and its object now (authored, with the map SAF's
    /// non-script-only channels BackGroundProcess stores).
    Node {
        name: Option<SceneCameraName>,
        object: SceneObject,
    },
}

/// A scene camera or target node's own object as the system left it when
/// another object took +0x10/+0x14. The native object outlives the
/// selection, so a later SelectCamera/SetCameraTarget (GetCameraObject
/// 27A850 / GetCameraTargetObject 27A790 find the same node by name) gets
/// it back with every edit made while it was active.
#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct SceneNodeState {
    pub name: SceneCameraName,
    pub object: SceneObject,
    /// A camera node's CCamera lens fields; `None` for a target node.
    pub lens: Option<CameraLens>,
    /// A camera node's CTargetObject +0x210 as it was left; `None` for a
    /// target node.
    pub look: Option<LookRef>,
}

/// The object a camera's CTargetObject +0x210 points at, by identity.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum LookRef {
    /// CRadiCameraSystem+0x104, the system's own target.
    OwnTarget,
    /// A scene target node, as GetCameraTargetObject 27A790 names it.
    Node(SceneCameraName),
    /// The authored target node of this camera, which no target name finds.
    CameraTarget(SceneCameraName),
    /// +0x210 is 0 (the constructor's, 1B5364): the view is the camera's
    /// own posture.
    Zero,
}

pub struct CameraScene<'a> {
    pub source: &'a mut dyn CameraSceneSource,
    pub screen: [i16; 2],
}

/// The session's camera: the ported system plus the state a session must hold
/// for it — which character the capture named, and what the last Run produced.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct SessionCamera {
    pub system: CameraSystem,

    pub(super) scene_map: Option<u32>,
    pub(super) selected_camera: Option<SceneCameraName>,
    pub(super) selected_target: Option<SceneCameraName>,
    pub(super) parent_target: Option<SceneCameraName>,
    /// The camera's +0x208 when SetValue type 25 made it a background node
    /// (220D88), by name; the session resolves its +0xD0 every Run.
    pub(super) parent_node: Option<[u8; 16]>,
    /// The node a selection's SetOneValue made the incoming camera's parent.
    pub(super) pending_parent_node: Option<[u8; 16]>,
    /// The target's +0x208 when SetValue type 25 or 26 made it a background
    /// node (220D88, 220E1C); SetCameraTarget clears it (27A0EC).
    pub(super) target_parent_node: Option<[u8; 16]>,
    /// The node SetCameraTarget's SetOneValue (27A154) made the incoming
    /// target's parent.
    pub(super) pending_target_parent_node: Option<[u8; 16]>,
    pub(super) fallback_target: SceneObject,
    /// CRadiCameraSystem+0x100, the system's own camera, as a selected scene
    /// camera left it (SelectCamera 27A1AC..27A1EC). GetCameraObject 27A8F8
    /// still answers it for cut 0 or an absent node.
    pub(super) fallback_camera: SceneObject,
    /// That own camera's CCamera lens fields, kept while a scene camera is
    /// the active +0x10 and the active lens belongs to it.
    pub(super) fallback_lens: CameraLens,
    /// GetCameraObject found a scene node (by pose or authored lens) at the
    /// last SelectCamera, so +0x10 is not +0x100.
    pub(super) scene_camera_active: bool,
    /// Scene nodes of the current FSS tree that were active and then left,
    /// one row per node name.
    pub(super) scene_nodes: Vec<SceneNodeState>,
    /// The active camera's +0x210 when it is not +0x14: SelectCamera
    /// 27A180 keeps the incoming camera's own, SetCameraTarget 27A0F8 makes
    /// it +0x14 again. `None` is +0x14.
    pub(super) camera_look: Option<LookRef>,
    /// +0x100's +0x210 as a scene camera found it (27A1AC); `None` before.
    pub(super) fallback_look: Option<LookRef>,
    /// gpBackGround+0x10's own fields SetValue stores into (types 12/13 and
    /// 19-21), carried through its SetOneValue and SetValues calls in
    /// retail order. AttachData_Main makes a new controller (275A1C) per
    /// map, so they start unwritten.
    pub(super) saf_controller: crate::camera_runtime::SafControllerFields,
    /// The same fields before the last BackGroundProcess SetValues pass,
    /// which a later look at that pass's stores starts from again.
    pub(super) saf_controller_before_pass: crate::camera_runtime::SafControllerFields,
    /// gpLightManager +0x310 stores a selection's SetOneValue made (types
    /// 79-81), for the Run's camera stage to hand to the light manager.
    pub(super) pending_ambient_310: [Option<f32>; 4],
    /// The gpLightManager +0x370/+0x380 stores (types 332-335) of the same.
    pub(super) pending_hemisphere: [Option<[f32; 3]>; 2],
    /// The fog stores a selection's SetOneValue made (types 82-88) into
    /// the camera it made active, which this Run's SetWldFog follows. The
    /// stores themselves are that camera's lens fields.
    pub(super) pending_fog: crate::camera_runtime::FogFieldStores,

    pub capture_character: Option<(u16, u16)>,
    /// CCharacterCapture+0x90: the captured node's name, all zero for the
    /// character root (Command_55 modes 1 and 2, USA 2D6510).
    pub capture_node: [u8; 16],
    /// The frame the last Run produced.
    pub frame: Option<CameraFrame>,
    /// The first frame this session produced, kept for the report: it is the
    /// tick from which the published `+0x260` is the event's own lens rather
    /// than the constructor's.
    pub first_frame: Option<CameraFrame>,
    /// The Run [`Self::first_frame`] was produced on.
    pub first_frame_tick: Option<u64>,

    pub bound_lens: Option<BoundSceneLens>,

    pub cuts: Vec<CameraCut>,

    pub pending_cut: Option<(SceneCameraName, bool)>,
    pub stats: CameraStats,

    pub rail_frame: f32,

    pub rail_duration: f32,

    pub rail_switch_duration: f32,

    pub rail_forced: Option<usize>,

    pub rail_landscape_duration_pending: bool,
    /// Rail byte+5 bit 1: MoveCameraRail's bool, which StartRailCam keeps
    /// (2C0224..2C0250) and Process answers with SetCameraTarget after each
    /// SelectCamera (2BFFE8..2C000C). SettingMap passes true (274C1C).
    pub rail_target: bool,
    /// The four native controllers at +0xE0..+0xEC, represented by values.
    pub rail_transition: Option<crate::camera_rail::RailTransition>,

    pub rail_current: Option<usize>,
    /// The last [`crate::camera_rail::RailSolve`]: `+0x08`, `+0x0C`, `+0x10`.
    pub rail_solve: Option<crate::camera_rail::RailSolve>,
    /// The provider owns no rail table for the displayed map, so the solve
    /// could not run. Reporting only.
    pub rail_table_unresolved: bool,

    pub rail_player_unresolved: bool,

    pub rail_sample_refused: bool,

    pub display_option: DisplayOption,
}

impl Default for SessionCamera {
    fn default() -> Self {
        Self {
            // InitBgCamera 27AA20 never sets +0x100's +0x210, so the
            // constructor's 0 (1B5364) stands until a SetCameraTarget.
            system: {
                let mut system = CameraSystem::new();
                system.set_camera_look(crate::camera_runtime::CameraLook::Posture);
                system
            },
            scene_map: None,
            selected_camera: None,
            selected_target: None,
            parent_target: None,
            parent_node: None,
            pending_parent_node: None,
            target_parent_node: None,
            pending_target_parent_node: None,
            fallback_target: SceneObject {
                position: [0.0, 0.0, 1000.0],
                ..SceneObject::default()
            },
            fallback_camera: SceneObject::default(),
            fallback_lens: CameraLens::default(),
            scene_camera_active: false,
            scene_nodes: Vec::new(),
            camera_look: Some(LookRef::Zero),
            fallback_look: None,
            saf_controller: Default::default(),
            saf_controller_before_pass: Default::default(),
            pending_ambient_310: [None; 4],
            pending_hemisphere: [None; 2],
            pending_fog: Default::default(),
            capture_character: None,
            capture_node: [0; 16],
            frame: None,
            first_frame: None,
            first_frame_tick: None,
            bound_lens: None,
            cuts: Vec::new(),
            pending_cut: None,
            stats: CameraStats::default(),
            rail_frame: 0.0,
            rail_duration: 0.0,
            rail_switch_duration: -1.0,
            rail_forced: None,
            rail_landscape_duration_pending: false,
            rail_target: false,
            rail_transition: None,
            rail_current: None,
            rail_solve: None,
            rail_table_unresolved: false,
            rail_player_unresolved: false,
            rail_sample_refused: false,
            display_option: DisplayOption::DEFAULT,
        }
    }
}

/// What applying one [`CameraRequest`] needs from outside the camera module.
pub enum CameraOutcome {
    /// Applied in full.
    Applied,
    /// Applied, and the named scene object could not be resolved.
    SceneUnresolved(SceneCameraName),
    /// Not applied; the reason is a typed camera diagnostic.
    Reported(CameraDiagnostic),
    /// Not applied; the reason is not one `CameraDiagnostic` names.
    Unowned(&'static str),
}

impl SessionCamera {
    /// A session entered at a map rather than at boot. On the console every
    /// such map follows the attached title map, whose DetachData ran
    /// SetCameraTarget(0, 0, 0) (275454): +0x100's +0x210 is +0x14. A first
    /// map with nothing attached (DetachData returns at 2753FC) keeps the
    /// constructor's 0, as `enter_native_title_map` does.
    pub(crate) fn entered(display_option: DisplayOption) -> Self {
        let mut camera = Self {
            display_option,
            ..Self::default()
        };
        camera
            .system
            .set_camera_look(crate::camera_runtime::CameraLook::Target);
        camera
    }

    pub(crate) fn release_rail_interpolator(&mut self) {
        self.system.release_rail_interpolator();
        self.rail_transition = None;
    }

    /// USA rail Init at full SettingMap and primary DetachData. The native
    /// stores reset the switch duration, not the first duration or rail frame.
    pub(crate) fn native_rail_init(&mut self) {
        self.release_rail_interpolator();
        self.rail_switch_duration = 0.0;
    }

    /// USA DetachData275434..54B0 detaches the selected scene objects and
    /// releases both point-to-point controllers before rail Init. SettingMap
    /// calls only rail Init; sharing that narrower reset left a cutscene's
    /// target animation running over the next battle's one-frame capture.
    pub(crate) fn native_primary_detach(&mut self) {
        // 275434..275458: SelectCamera(0, 0, 0), SetCameraTarget(0, 0, 0).
        self.select_own_objects();
        self.system.clear_mode();
        self.reset_scene_objects();
        self.native_rail_init();
    }

    /// SelectCamera(0, 0, 0) then SetCameraTarget(0, 0, 0): GetCameraObject
    /// and GetCameraTargetObject answer +0x100/+0x104 (27A8F8), which return
    /// with the object and lens a scene node left them; SelectCamera's own
    /// stores (27A1AC..27A2F8) then apply, and its SetOneValue is skipped for
    /// +0x100 (27A304).
    fn select_own_objects(&mut self) {
        self.keep_outgoing_camera();
        self.keep_outgoing_target();
        let returning = self.scene_camera_active;
        self.system
            .select_camera(returning.then_some(self.fallback_lens), None);
        if returning {
            self.system.set_camera_object(self.fallback_camera);
        }
        // SetCameraTarget 27A0B4..27A0E4 clears the outgoing pivot and
        // installs +0x104, unchanged when it is already the target.
        if self.selected_target.is_some() {
            self.system
                .select_target_object(Some(self.fallback_target), None, false);
        } else {
            self.system.select_target_object(None, None, true);
        }
        self.scene_camera_active = false;
        self.selected_camera = None;
        self.selected_target = None;
        self.parent_target = None;
        self.parent_node = None;
        // 27A0EC: the +0x104 that SetCameraTarget installs has no +0x208.
        self.target_parent_node = None;
        // The SetCameraTarget makes +0x100's +0x210 the +0x104 (27A0F8).
        self.camera_look = None;
    }

    /// CameraProcess_CharaPos 278984..278990 stores 0 into the active
    /// camera's +0x210 and +0x208 on every Run of mode 5, so the session's
    /// records of both read zero afterwards. Call after the camera Run, before
    /// the look and the node parent are re-installed.
    pub fn settle_character_position(&mut self) {
        if self.system.halt_byte() == 0
            && self.system.mode() == crate::camera_runtime::CameraMode::CharacterPosition
        {
            self.camera_look = Some(LookRef::Zero);
            self.parent_target = None;
            self.parent_node = None;
        }
    }

    /// GetCameraTargetObject's object at +0x14, by identity.
    fn target_identity(&self) -> LookRef {
        self.selected_target
            .map_or(LookRef::OwnTarget, LookRef::Node)
    }

    /// The active camera's +0x210, by identity.
    fn camera_look_identity(&self) -> LookRef {
        self.camera_look.unwrap_or_else(|| self.target_identity())
    }

    /// SelectCamera 27A180 never writes the incoming camera's +0x210, so it
    /// looks at its own object: +0x14 when that is the same object, else the
    /// object as the system or a kept node left it. `None` (a first
    /// selection, whose authored +0x210 no source answers) keeps +0x14.
    fn install_camera_look(
        &mut self,
        scene: &mut CameraScene<'_>,
        camera: SceneCameraName,
        look: Option<LookRef>,
    ) {
        use crate::camera_runtime::CameraLook;
        let look = look.filter(|look| *look != self.target_identity());
        let object = match look {
            None | Some(LookRef::Zero) => None,
            // +0x104 is not +0x14, so it holds what SetCameraTarget left.
            Some(LookRef::OwnTarget) => Some(self.fallback_target),
            Some(LookRef::Node(name)) => match self.scene_node(name) {
                Some(state) => Some(self.returning_scene_object(scene, state, false)),
                None => match scene.source.authored_look(camera) {
                    Some(AuthoredLook::Node {
                        name: Some(authored),
                        object,
                    }) if authored == name => Some(object),
                    _ => scene.source.local_object(name),
                },
            },
            Some(LookRef::CameraTarget(owner)) => match scene.source.authored_look(owner) {
                Some(AuthoredLook::Node { object, .. }) => Some(object),
                _ => None,
            },
        };
        let installed = match (look, object) {
            (None, _) => CameraLook::Target,
            (Some(LookRef::Zero), _) => CameraLook::Posture,
            (Some(_), Some(object)) => CameraLook::Object(object),
            // An object no source answers any more leaves +0x14 in view.
            (Some(_), None) => CameraLook::Target,
        };
        self.camera_look = match installed {
            CameraLook::Target => None,
            _ => look,
        };
        self.system.set_camera_look(installed);
    }

    /// A first selection's +0x210: the camera record's own target node
    /// (CreateTree 23BD08..23BD10), or 0. `None` when the source cannot say.
    fn authored_look_ref(scene: &mut CameraScene<'_>, camera: SceneCameraName) -> Option<LookRef> {
        match scene.source.authored_look(camera)? {
            AuthoredLook::Zero => Some(LookRef::Zero),
            AuthoredLook::Node {
                name: Some(target), ..
            } => Some(LookRef::Node(target)),
            AuthoredLook::Node { name: None, .. } => Some(LookRef::CameraTarget(camera)),
        }
    }

    /// The object a scene node left when it was last active, if it was.
    pub(crate) fn scene_node(&self, name: SceneCameraName) -> Option<SceneNodeState> {
        self.scene_nodes
            .iter()
            .find(|state| state.name == name)
            .copied()
    }

    fn keep_scene_node(&mut self, state: SceneNodeState) {
        match self
            .scene_nodes
            .iter_mut()
            .find(|row| row.name == state.name)
        {
            Some(row) => *row = state,
            None => self.scene_nodes.push(state),
        }
    }

    /// SelectCamera 27A1AC..27A1E8: the outgoing camera node keeps its
    /// object and CCamera fields, with its pivot cleared and its +0x208
    /// parent zeroed (the system's camera parent, which `select_camera`
    /// clears).
    fn keep_outgoing_camera(&mut self) {
        if let Some(name) = self.selected_camera {
            let mut object = self.system.camera();
            object.pivot = [0.0, 0.0, 0.0, 1.0];
            let lens = Some(*self.system.lens());
            let look = Some(self.camera_look_identity());
            self.keep_scene_node(SceneNodeState {
                name,
                object,
                lens,
                look,
            });
        }
    }

    /// SetCameraTarget 27A0B4..27A0C8: the outgoing target node keeps its
    /// object with its pivot cleared.
    fn keep_outgoing_target(&mut self) {
        if let Some(name) = self.selected_target {
            let mut object = self.system.target();
            object.pivot = [0.0, 0.0, 0.0, 1.0];
            self.keep_scene_node(SceneNodeState {
                name,
                object,
                lens: None,
                look: None,
            });
        }
    }

    /// A selection's SetOneValue (27A354/27A154) also writes the SAF
    /// controller's own fields and the other live objects. SetWldFog follows
    /// it: in SelectCamera itself (27A360), else in this Run's CameraProcess
    /// (279128).
    fn take_selection_stores(
        &mut self,
        values: crate::camera_runtime::AnimationValues,
        target: bool,
    ) {
        self.saf_controller = values.controller;
        for (slot, value) in self.pending_ambient_310.iter_mut().zip(values.ambient_310) {
            if value.is_some() {
                *slot = value;
            }
        }
        self.pending_fog.merge(values.fog);
        // Types 25/26 store the selected object's own +0x208.
        if values.parent_208.is_some() {
            if target {
                self.pending_target_parent_node = values.parent_208;
            } else {
                self.pending_parent_node = values.parent_208;
            }
        }
        for (slot, value) in self
            .pending_hemisphere
            .iter_mut()
            .zip([values.hemisphere_370, values.hemisphere_380])
        {
            if value.is_some() {
                *slot = value;
            }
        }
    }

    /// A first selection's SetOneValue: the source's local already carries
    /// the node's own channels; the stores outside it are taken here.
    fn first_selection_stores(&mut self, scene: &mut CameraScene<'_>, name: SceneCameraName) {
        if let Ok(Some(values)) = scene.source.animation_values(name, self.saf_controller) {
            self.take_selection_stores(values, name.target);
        }
    }

    /// A kept node as it is now: the object it was left as, with what the
    /// selection's SetOneValue stores when `selected`, else what
    /// BackGroundProcess keeps storing. A refused entry leaves the source's
    /// sampled local, as a first selection takes.
    fn returning_scene_object(
        &mut self,
        scene: &mut CameraScene<'_>,
        state: SceneNodeState,
        selected: bool,
    ) -> SceneObject {
        let mut object = state.object;
        let values = if selected {
            scene
                .source
                .animation_values(state.name, self.saf_controller)
        } else {
            scene
                .source
                .background_values(state.name, self.saf_controller_before_pass)
        };
        match values {
            Ok(Some(values)) => {
                values.apply(&mut object, None);
                if selected {
                    self.take_selection_stores(values, state.name.target);
                }
            }
            Ok(None) => {}
            Err(_) => {
                if let Some(local) = scene.source.local_object(state.name) {
                    object = local;
                }
            }
        }
        object
    }

    fn fold_look_digest(look: Option<LookRef>, word: &mut dyn FnMut(u32)) {
        let name = match look {
            None => return word(0),
            Some(LookRef::OwnTarget) => return word(1),
            Some(LookRef::Zero) => return word(4),
            Some(LookRef::Node(name)) => {
                word(2);
                name
            }
            Some(LookRef::CameraTarget(name)) => {
                word(3);
                name
            }
        };
        word(u32::from(name.selector));
        word(name.cut);
        word(u32::from(name.target));
    }

    /// The kept scene nodes, for the checkpoint digest.
    fn fold_scene_nodes_digest(&self, word: &mut dyn FnMut(u32)) {
        word(0x4e4f_4445);
        Self::fold_look_digest(self.camera_look, word);
        Self::fold_look_digest(self.fallback_look, word);
        word(self.scene_nodes.len() as u32);
        for state in &self.scene_nodes {
            word(u32::from(state.name.selector));
            word(state.name.cut);
            word(u32::from(state.name.target));
            Self::fold_look_digest(state.look, word);
            state.object.fold_digest(word);
            word(u32::from(state.lens.is_some()));
            if let Some(lens) = state.lens {
                for value in [
                    lens.roll_214,
                    lens.distance_244,
                    lens.field_250,
                    lens.scale_254,
                    lens.scale_258,
                    lens.angle_260,
                    lens.field_274,
                    lens.ratio_27c,
                    lens.shake_3f0,
                ]
                .into_iter()
                .chain(lens.viewport_290)
                .chain(lens.viewport_2a0)
                {
                    word(value.to_bits());
                }
                word(u32::from(lens.flag_3dd));
                word(
                    u32::from(lens.track_3de)
                        | (u32::from(lens.manager_3e0) << 1)
                        | (u32::from(lens.manager_3e1) << 2),
                );
                if lens.fog != Default::default() {
                    lens.fog.fold_digest(word);
                }
            }
        }
    }

    pub(crate) fn fold_rail_digest(&self, word: &mut dyn FnMut(u32)) {
        // The SAF controller's own fields and the stores into other live
        // objects, folded only once a SetValue has made any.
        if self.saf_controller != Default::default()
            || self.saf_controller_before_pass != Default::default()
            || self.pending_ambient_310 != [None; 4]
            || self.pending_hemisphere != [None; 2]
            || self.parent_node.is_some()
            || self.pending_parent_node.is_some()
            || self.target_parent_node.is_some()
            || self.pending_target_parent_node.is_some()
            || !self.pending_fog.is_empty()
            || self.system.lens().fog != Default::default()
            || self.fallback_lens.fog != Default::default()
        {
            word(0x5afc_4c00);
            self.saf_controller.fold_digest(word);
            self.saf_controller_before_pass.fold_digest(word);
            for lane in self.pending_ambient_310 {
                word(u32::from(lane.is_some()));
                word(lane.map_or(0, f32::to_bits));
            }
            self.pending_fog.fold_digest(word);
            if self.target_parent_node.is_some() || self.pending_target_parent_node.is_some() {
                word(0x7a52_0208);
                for node in [self.target_parent_node, self.pending_target_parent_node] {
                    for chunk in node.unwrap_or_default().chunks_exact(4) {
                        word(u32::from_le_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]));
                    }
                }
            }
            for node in [self.parent_node, self.pending_parent_node] {
                word(u32::from(node.is_some()));
                for chunk in node.unwrap_or_default().chunks_exact(4) {
                    word(u32::from_le_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]));
                }
            }
            for colour in self.pending_hemisphere {
                word(u32::from(colour.is_some()));
                for value in colour.unwrap_or_default() {
                    word(value.to_bits());
                }
            }
            self.system.lens().fog.fold_digest(word);
            self.fallback_lens.fog.fold_digest(word);
        }
        self.fold_scene_nodes_digest(word);
        self.system.fold_capture_offset_digest(word);
        self.system.fold_scene_parent_digest(word);
        self.system.fold_vibration_digest(word);
        word(u32::from(self.parent_target.is_some()));
        if let Some(name) = self.parent_target {
            word(u32::from(name.selector));
            word(name.cut);
            word(u32::from(name.target));
        }
        for value in self
            .fallback_target
            .position
            .into_iter()
            .chain(self.fallback_target.pivot)
        {
            word(value.to_bits());
        }
        for value in self.fallback_target.scale {
            word(value.to_bits());
        }
        word(u32::from(self.fallback_target.basis.is_some()));
        if let Some(basis) = self.fallback_target.basis {
            for value in basis.into_iter().flatten() {
                word(value.to_bits());
            }
        }
        for value in self
            .fallback_camera
            .position
            .into_iter()
            .chain(self.fallback_camera.pivot)
        {
            word(value.to_bits());
        }
        word(u32::from(self.scene_camera_active));
        for value in [
            self.fallback_lens.roll_214,
            self.fallback_lens.angle_260,
            self.fallback_lens.field_274,
            self.fallback_lens.scale_258,
        ] {
            word(value.to_bits());
        }
        word(0x5241_494c);
        word(1);
        word(u32::from(self.system.mode().as_byte()));
        word(u32::from(self.system.is_suspended()));
        word(u32::from(self.system.rail_busy()));
        for index in [self.rail_current, self.rail_forced] {
            word(u32::from(index.is_some()));
            if let Some(index) = index {
                let value = index as u64;
                word(value as u32);
                word((value >> 32) as u32);
            }
        }
        for value in [
            self.rail_frame,
            self.rail_duration,
            self.rail_switch_duration,
        ] {
            word(value.to_bits());
        }
        word(u32::from(self.rail_landscape_duration_pending));
        word(u32::from(self.rail_target));
        word(u32::from(self.rail_transition.is_some()));
        if let Some(transition) = &self.rail_transition {
            transition.fold_digest(word);
        }
    }

    /// Bind scene-object identity to one displayed map. A map replacement
    /// creates another FSS tree, so an equal `AnimCam01` name is no longer the
    /// same native object and must resolve its new authored pose.
    pub fn set_scene_map(&mut self, map: Option<u32>) {
        if self.scene_map != map {
            self.scene_map = map;
            self.reset_scene_objects();
            // The new map's AttachData_Main makes a new background SAF
            // controller (275A0C) and its CreateTree installs the fog the
            // record carries, so no earlier SetValue store stands.
            self.saf_controller = Default::default();
            self.saf_controller_before_pass = Default::default();
            self.pending_fog = Default::default();
            self.pending_parent_node = None;
            self.pending_target_parent_node = None;
            self.system.lens_mut().fog = Default::default();
            self.fallback_lens.fog = Default::default();
        }
    }

    pub fn reset_scene_objects(&mut self) {
        // A scene object still active belongs to the replaced tree; native
        // teardown has selected +0x100/+0x104 back by now (DetachData
        // 275440/275454, battle return's SelectCamera(0, 0)).
        if self.scene_camera_active || self.selected_target.is_some() {
            self.select_own_objects();
        }
        self.selected_camera = None;
        self.selected_target = None;
        self.parent_target = None;
        self.parent_node = None;
        self.target_parent_node = None;
        self.system.set_target_node_parent(None);
        // A new FSS generation cannot retain pointers into the replaced tree,
        // and its nodes are new objects with their authored state.
        let _ = self.system.bind_camera_target(false);
        self.scene_nodes.clear();
        // Every teardown path that drops the tree makes +0x14 the +0x104
        // first (DetachData 275454); no +0x210 keeps a node of it.
        let of_tree = |look: Option<LookRef>| {
            matches!(look, Some(LookRef::Node(_) | LookRef::CameraTarget(_)))
        };
        if of_tree(self.camera_look) {
            self.camera_look = None;
            self.system
                .set_camera_look(crate::camera_runtime::CameraLook::Target);
        }
        if of_tree(self.fallback_look) {
            self.fallback_look = None;
        }
    }

    #[must_use]
    pub fn captured_object(position: Vector3, ground: Option<f32>) -> CapturedObject {
        let world: MatrixRows = [
            [1.0, 0.0, 0.0, position.x],
            [0.0, 1.0, 0.0, position.y],
            [0.0, 0.0, 1.0, position.z],
            [0.0, 0.0, 0.0, 1.0],
        ];
        CapturedObject {
            world,
            ground_height: ground,
        }
    }

    /// Apply one decoded request. Scene lookups the session owns are supplied
    /// through `scene`, which answers the world position of a named camera or
    /// target object and the authored lens of a named camera, or `None` when
    /// the provider does not own it.
    pub fn apply(&mut self, request: CameraRequest, scene: &mut CameraScene<'_>) -> CameraOutcome {
        match request {
            CameraRequest::SelectCamera { selector, cut } => {
                let name = SceneCameraName {
                    selector: selector as u8,
                    cut,
                    target: false,
                };

                let same_object = self.selected_camera == Some(name);
                // A node that was active before is the same native object,
                // edits and all; only a first selection reads its authored
                // local and lens.
                let kept = (!same_object).then(|| self.scene_node(name)).flatten();
                let object = match kept {
                    Some(state) => Some(self.returning_scene_object(scene, state, true)),
                    None => (!same_object)
                        .then(|| scene.source.local_object(name))
                        .flatten(),
                };
                if kept.is_none() && !same_object {
                    self.first_selection_stores(scene, name);
                }
                let position = object
                    .map(|object| object.position)
                    .or_else(|| (!same_object).then(|| scene.source.object(name)).flatten());

                let authored = if cut == 0 {
                    None
                } else {
                    scene.source.lens(name)
                };

                // GetCameraObject 27A850 answers the scene node SearchCamera
                // finds, else (cut 0 or no such node, 27A8F8) +0x100.
                let found = same_object || position.is_some() || authored.is_some();
                let returning = !found && self.scene_camera_active;
                let lens = if same_object {
                    None
                } else if let Some(lens) = kept.and_then(|state| state.lens) {
                    Some(lens)
                } else if found {
                    Some(match authored {
                        Some(lens) => CameraLens::from_authored(scene.screen, lens),
                        None => CameraLens::background_defaults(scene.screen[0], scene.screen[1]),
                    })
                } else {
                    // +0x100 keeps its own CCamera fields; SelectCamera
                    // 27A1F0..27A2A8 stores only +0x208/+0x254/+0x214/+0x3DE..
                    // +0x3E1/+0x250/+0x244, which `select_camera` applies.
                    returning.then_some(self.fallback_lens)
                };

                if !self.scene_camera_active && found && !same_object {
                    // 27A1AC..27A1EC: the outgoing +0x100 keeps its state with
                    // its pivot cleared while the scene camera takes +0x10.
                    self.fallback_camera = self.system.camera();
                    self.fallback_camera.pivot = [0.0, 0.0, 0.0, 1.0];
                    self.fallback_lens = *self.system.lens();
                    self.fallback_look = Some(self.camera_look_identity());
                }
                if !same_object {
                    self.keep_outgoing_camera();
                }
                self.system.select_camera(lens, position);
                self.parent_target = None;
                self.parent_node = None;
                if let Some(object) = object {
                    self.system.set_camera_object(object);
                } else if returning {
                    self.system.set_camera_object(self.fallback_camera);
                }
                // 27A1EC..27A2B4 never write the incoming camera's +0x210.
                if !same_object && (found || returning) {
                    let look = match kept {
                        _ if returning => self.fallback_look,
                        Some(state) => state.look,
                        None => Self::authored_look_ref(scene, name),
                    };
                    self.install_camera_look(scene, name, look);
                }
                self.scene_camera_active = found;
                self.selected_camera = (position.is_some() || same_object).then_some(name);
                self.pending_cut = Some((name, authored.is_some()));
                match authored {
                    Some(lens) => {
                        self.stats.lens_bound = self.stats.lens_bound.saturating_add(1);
                        self.bound_lens = Some(BoundSceneLens {
                            name,
                            lens,
                            tick: 0,
                        });
                    }
                    None => self.stats.lens_unbound = self.stats.lens_unbound.saturating_add(1),
                }
                // Cut 0 always names +0x100; only a missing named node is
                // left unresolved.
                if cut != 0 && position.is_none() && !same_object {
                    return CameraOutcome::SceneUnresolved(name);
                }
                CameraOutcome::Applied
            }
            CameraRequest::SetCameraTarget { selector, cut } => {
                let name = SceneCameraName {
                    selector: selector as u8,
                    cut,
                    target: true,
                };
                let same_object = self.selected_target == Some(name);
                // 27A0EC: the incoming +0x14's +0x208 is 0 before its
                // SetOneValue (27A154) runs.
                self.target_parent_node = None;
                self.pending_target_parent_node = None;
                let kept = (!same_object).then(|| self.scene_node(name)).flatten();
                let object = match kept {
                    Some(state) => Some(self.returning_scene_object(scene, state, true)),
                    None => (!same_object)
                        .then(|| scene.source.local_object(name))
                        .flatten(),
                };
                if kept.is_none() && !same_object {
                    self.first_selection_stores(scene, name);
                }
                let position = object
                    .map(|object| object.position)
                    .or_else(|| (!same_object).then(|| scene.source.object(name)).flatten());
                let selected = (position.is_some() || same_object).then_some(name);
                if self.selected_target.is_none() {
                    self.fallback_target = self.system.target();
                    self.fallback_target.pivot = [0.0, 0.0, 0.0, 1.0];
                }
                let reuse_parent = self.system.retained_camera_parent().is_some()
                    && self.parent_target == selected;
                let object = object.or_else(|| {
                    if selected.is_none() {
                        Some(self.fallback_target)
                    } else {
                        position.map(|position| SceneObject {
                            position,
                            basis: None,
                            posture: None,
                            ..SceneObject::default()
                        })
                    }
                });
                if !same_object {
                    self.keep_outgoing_target();
                }
                self.system.select_target_object(
                    object,
                    position,
                    self.selected_target == selected,
                );
                if reuse_parent {
                    self.system.restore_parent_as_target();
                }
                self.selected_target = selected;
                // 27A0F0..27A0F8: the active camera's +0x210 is +0x14.
                self.camera_look = None;
                // GetCameraTargetObject 27A790 answers +0x104 for cut 0.
                if cut != 0 && position.is_none() && !same_object {
                    return CameraOutcome::SceneUnresolved(name);
                }
                CameraOutcome::Applied
            }
            // World owns the display-manager bitset this tail marks.
            CameraRequest::HardCut => CameraOutcome::Applied,
            CameraRequest::ClearMode => {
                self.system.clear_mode();
                CameraOutcome::Applied
            }
            CameraRequest::RlhMode { flags, suppressed } => {
                self.system.set_orbit_mode(flags, suppressed);
                CameraOutcome::Applied
            }
            CameraRequest::OrbitTransform {
                frames,
                yaw,
                radius,
                height,
                distance,
                ..
            } => {
                if let Some(yaw) = yaw {
                    self.system.orbit.set_yaw(yaw, frames);
                }
                self.system
                    .orbit
                    .set_dimensions(radius, height, distance, frames);
                CameraOutcome::Applied
            }
            CameraRequest::OrbitLimits(values) => {
                self.system.orbit.limits = values;
                CameraOutcome::Applied
            }
            CameraRequest::OrbitCollisionHeight(value) => {
                self.system.orbit.collision_height = value;
                CameraOutcome::Applied
            }
            CameraRequest::MoveRail { restart, duration } => {
                if self.system.move_camera_rail(duration).is_err() {
                    return CameraOutcome::Unowned(
                        "native rail start has an unqualified nonfinite duration",
                    );
                }
                self.rail_current = None;
                self.rail_solve = None;
                self.rail_forced = None;
                self.rail_landscape_duration_pending = true;
                self.rail_transition = None;
                // Command_51 mode 3 passes argument bit 4 (2D7638..2D7644).
                self.rail_target = restart;
                if restart {
                    self.rail_frame = 0.0;
                }
                self.rail_duration = duration;
                self.rail_switch_duration = -1.0;
                CameraOutcome::Applied
            }
            CameraRequest::CharacterPositionMode => {
                self.system.set_character_position_mode();
                CameraOutcome::Applied
            }
            CameraRequest::BindCameraTarget(bind) => match self.system.bind_camera_target(bind) {
                Ok(()) => {
                    self.parent_target = if bind { self.selected_target } else { None };
                    self.parent_node = None;
                    CameraOutcome::Applied
                }
                Err(_) => CameraOutcome::Unowned(
                    "opcode 0x51 mode 14 needs the selected target's qualified local rotation/scale basis",
                ),
            },
            CameraRequest::SetCameraPosition(position) => {
                self.system.set_camera_position(position);
                CameraOutcome::Applied
            }
            CameraRequest::SetTargetPosition(position) => {
                self.system.set_target_position(position);
                CameraOutcome::Applied
            }
            CameraRequest::PlayAnimation {
                mode,
                values: [start, end, speed],
            } => {
                // 279E4C..279F68: with no end, slot +0x18 searches the target
                // object's controllers and +0x1C the camera's. The system's
                // own object (no selected scene node) binds none.
                let mut spans = [-1.0f32; 2];
                if end == 0.0 {
                    let objects = [self.selected_target, self.selected_camera];
                    for (index, selected) in objects.into_iter().enumerate() {
                        if u32::from(mode) & (1 << (index + 6)) == 0 {
                            continue;
                        }
                        let Some(name) = selected else {
                            continue;
                        };
                        let Some(found) = scene.source.animation_spans(name) else {
                            return CameraOutcome::Unowned(
                                "opcode 0x53 needs the background SAF controllers of the selected camera object",
                            );
                        };
                        spans[index] = found
                            .into_iter()
                            .fold(-1.0, |last, span| if span <= last { last } else { span });
                    }
                }
                self.system
                    .play_camera_animation(u32::from(mode), start, end, speed, spans);
                CameraOutcome::Applied
            }
            CameraRequest::MoveCamera {
                kind,
                flags,
                offset_mode,
                source,
                frames,
                offset,
                destination,
                // Sources 3, 4 and 5 were resolved into `destination` (and a
                // source-5 mode-2 offset rotated) by the session before this
                // call (`World::resolve_camera_node`).
                node: _,
                object,
            } => {
                // 2D699C/2D6B54/2D6CB0: offset mode 2 dots the whole offset
                // quad with each row of the source's +0x90 matrix, so each
                // row's translation lane meets offset +0xAC, which Command_54
                // never writes (2D68F4..2D690C store x, y, z only; only mode
                // 0 zeroes the quad, 2D6918). +0xAC is a slot of Command_54's
                // own 0xD0-byte frame, entered through __ptmf_scall's jr t9
                // (1425EC) from StepProcess 2C5A18, so it holds whatever the
                // previous handler's frame left at StepProcess sp - 0x24.
                // Only source 5's rows (micro 0xE4, 2D6D98) carry no
                // translation; a missing source 3/4 object returns -1 first
                // (2D6BE8/2D6D40).
                let reaches_matrix = match source.0 {
                    0 | 1 => true,
                    3 | 4 => destination.is_some(),
                    _ => false,
                };
                if offset_mode == 2 && reaches_matrix {
                    return CameraOutcome::Unowned(
                        "opcode 0x54 offset mode 2 adds the source matrix translation times Command_54's unwritten stack word +0xAC",
                    );
                }
                let offset = offset.unwrap_or_default();
                let mut unresolved = None;
                let base = match (destination, object) {
                    (Some(world), _) => world,
                    (
                        None,
                        Some(crate::camera_runtime::MoveSourceObject::Scene { selector, cut }),
                    ) => {
                        let target = source.0 == 1;
                        let name = SceneCameraName {
                            selector,
                            cut,
                            target,
                        };
                        // GetCameraObject 27A850 / GetCameraTargetObject 27A790
                        // answer the named cut, else (cut 0, or no such node)
                        // the system's own object +0x100/+0x104 (27A8F8);
                        // never null. While a scene object holds +0x10/+0x14,
                        // the own one keeps the state it was left in.
                        let (selected, scene_active, active, own) = if target {
                            (
                                self.selected_target,
                                self.selected_target.is_some(),
                                self.system.target(),
                                self.fallback_target,
                            )
                        } else {
                            (
                                self.selected_camera,
                                self.scene_camera_active,
                                self.system.camera(),
                                self.fallback_camera,
                            )
                        };
                        let own = if scene_active { own } else { active };
                        if cut != 0 && selected == Some(name) {
                            active.world_position()
                        } else if let Some(position) =
                            (cut != 0).then(|| scene.source.object(name)).flatten()
                        {
                            position
                        } else {
                            if cut != 0 {
                                unresolved = Some(name);
                            }
                            own.world_position()
                        }
                    }
                    // 2D6BE0/2D6BE8/2D6D40: a missing source character, node
                    // or map object returns -1 before MoveCameraEtc.
                    _ => {
                        return CameraOutcome::Reported(CameraDiagnostic::MoveSourceUnresolved(
                            source.0,
                        ));
                    }
                };
                // 2D6E24..2D6E54: add.s, then cvt.w.s into the halfwords.
                let world: [f32; 3] = std::array::from_fn(|lane| {
                    crate::camera_runtime::r5900::add(base[lane], offset[lane])
                });

                let record = MoveRecord::position(
                    [
                        world[0] as i32 as i16,
                        world[1] as i32 as i16,
                        world[2] as i32 as i16,
                    ],
                    frames,
                );
                self.system.move_camera_etc(kind, flags, &[record]);
                match unresolved {
                    Some(name) => CameraOutcome::SceneUnresolved(name),
                    None => CameraOutcome::Applied,
                }
            }
            CameraRequest::CaptureTarget {
                coefficient,
                character,
                variant,
                node,
            } => {
                self.system.arm_capture(coefficient);
                self.capture_character =
                    (coefficient != 0.0 && character != 0).then_some((character, variant));
                // SetTargetCharacter 291140 keeps the node name (strncpy 15);
                // the session resolved a default name to bytes or the root.
                self.capture_node = match node {
                    crate::camera_runtime::MoveSourceNodeName::Operand(mut name) => {
                        name[15] = 0;
                        name
                    }
                    _ => [0; 16],
                };
                if coefficient == 0.0 {
                    // 2D6654: the release path also resets the coefficient.
                    self.system.set_camera_target_coefficient(1.0, 0.0);
                }
                CameraOutcome::Applied
            }
            CameraRequest::CaptureOffset { offset, rotate } => {
                self.system.set_capture_offset(offset, rotate);
                CameraOutcome::Applied
            }
            CameraRequest::CapturePosture {
                euler,
                alternate_product,
            } => {
                self.system.set_capture_posture(euler, alternate_product);
                CameraOutcome::Applied
            }
            CameraRequest::CaptureCoefficient {
                coefficient,
                duration,
            } => {
                self.system
                    .set_camera_target_coefficient(coefficient, duration);
                CameraOutcome::Applied
            }
            CameraRequest::CaptureYClamp { low, high } => {
                self.system.set_target_y_clamp(low, high);
                CameraOutcome::Applied
            }
            CameraRequest::MoveCurrent {
                kind,
                flags,
                records,
            } => {
                self.system.move_camera_etc(kind, flags, &records);
                CameraOutcome::Applied
            }
            CameraRequest::Vibration {
                camera: false,
                target: false,
                ..
            } => CameraOutcome::Applied,
            CameraRequest::Vibration {
                camera,
                target,
                attribute,
                values,
            } => {
                let vector = crate::camera_runtime::VibrationVector::from_script_words(
                    attribute,
                    values[0].to_bits(),
                    [
                        values[1], values[2], values[3], values[4], values[5], values[6],
                    ],
                );
                // Native Add30FD80 appends independently to the two managers.
                // Their Run order determines consumption of the shared noise RNG.
                if camera {
                    self.system.push_vibration(vector, false);
                }
                if target {
                    self.system.push_vibration(vector, true);
                }
                CameraOutcome::Applied
            }
            CameraRequest::VibrationClear { camera, target } => {
                self.system.clear_vibration(camera, target);
                CameraOutcome::Applied
            }
            CameraRequest::Animate {
                kind,
                flags,
                first,
                second,
                frames,
            } => {
                self.system
                    .move_camera_etc2(kind, flags, first, second, frames);
                CameraOutcome::Applied
            }
            CameraRequest::PlayFogColourAnim {
                flags,
                duration,
                from,
                to,
            } => {
                let current = self.system.environment_colour().unwrap_or(0);
                match self
                    .system
                    .play_fog_colour_anim(flags, duration, from, to, current)
                {
                    Ok(()) => CameraOutcome::Applied,
                    Err(_) => CameraOutcome::Unowned(
                        "opcode 0x59 mode 14 carried a non-finite duration, which auto rate base would put into `end` uncompared; nothing is armed",
                    ),
                }
            }
            CameraRequest::Flags { bit0, bit1, bit2 } => {
                self.system.set_camera_flags(bit0, bit1, bit2);
                CameraOutcome::Applied
            }
        }
    }

    #[must_use]
    pub fn tick_input_for_option(
        &self,
        sync: f32,
        option: DisplayOption,
        capture: Option<CapturedObject>,
        rail: Option<PosePair>,
        animation: Option<crate::camera_runtime::AnimationObjects>,
    ) -> TickInput {
        TickInput {
            sync_count: sync,
            screen: DEFAULT_SCREEN,
            display_mode: option.display_mode(),
            capture_source: capture,
            rail,
            animation,
            background: None,
        }
    }

    /// Build this Run's [`TickInput`].
    #[must_use]
    pub fn tick_input(
        &self,
        sync: f32,
        widescreen: bool,
        capture: Option<CapturedObject>,
        rail: Option<PosePair>,
        animation: Option<crate::camera_runtime::AnimationObjects>,
    ) -> TickInput {
        // `PlaybackPolicy::widescreen` is the same option seen as one bit, so
        // this is the option path with the byte reconstructed rather than a
        // second, drifting rule.
        self.tick_input_for_option(
            sync,
            DisplayOption::from_policy(widescreen),
            capture,
            rail,
            animation,
        )
    }

    #[must_use]
    pub fn wants_capture_source(&self) -> bool {
        self.capture_character.is_some() && self.system.capture().life_0c > 0.0
    }
}

/// USA Command55 reads SCR_DATA+0x10/+0x12 when no character operand is
/// present (0x002D6478), then applies the same common-character conversion
/// as an explicit operand. A zero operand also names the caller (0x002C7AB8).
pub(crate) fn resolve_capture_target(
    target: (u16, u16),
    defaults: (u16, u16),
    current_character: u16,
) -> (u16, u16) {
    let (character, variant) = if target.0 == 0 { defaults } else { target };
    (
        resolve_capture_character(character, current_character),
        variant,
    )
}

pub(crate) fn resolve_capture_character(character: u16, current_character: u16) -> u16 {
    if character == 0x26AC {
        current_character
    } else {
        character
    }
}

impl super::World {
    /// Command55 USA2D6488 resolves the calling SCR_DATA before storing the
    /// capture identity. Retail battle8001 uses9953, whose2C7978 arm reads
    /// local0; State_ProvisionalStart has put the battle subject in that word.
    /// A zero packed local is a missing target, not a second caller lookup.
    pub(super) fn resolve_script_capture_target(
        &self,
        target: (u16, u16),
        context: Option<(
            &crate::defaults::ScriptDefaults,
            &crate::event_values::ScriptValues,
        )>,
    ) -> std::io::Result<(u16, u16)> {
        let Some((defaults, locals)) = context else {
            return Ok(resolve_capture_target(
                target,
                self.slot_defaults,
                self.policy.current_character,
            ));
        };
        let (character, variant) = crate::abstraction::character(
            u32::from(target.0),
            u32::from(target.1),
            defaults,
            locals,
            |number| {
                if number == 9900 && self.session_seed.is_none() {
                    Ok(u32::from(self.policy.current_character))
                } else {
                    self.resolve_inventory_character(number)
                }
            },
            |number| {
                let pair = match number {
                    9950..=9952 => {
                        self.equipment_reference(number, (defaults.character, defaults.variant))?
                    }
                    9970..=9971 => self
                        .person_attachment_reference(number, defaults.character)
                        .ok_or_else(|| {
                            std::io::Error::other("camera attachment target is unavailable")
                        })?,
                    _ => {
                        return Err(std::io::Error::new(
                            std::io::ErrorKind::InvalidData,
                            "invalid camera external character reference",
                        ));
                    }
                };
                Ok((u32::from(pair.0), u32::from(pair.1)))
            },
        )?;
        // Capture_sub2913C4 ultimately uses GetCharacterClass2, which also
        // resolves a common9900 obtained from a default or packed local.
        Ok((
            resolve_capture_character(character as u16, self.policy.current_character),
            variant as u16,
        ))
    }
}

#[cfg(test)]
#[path = "../../tests/unit/world/camera/current_character_tests.rs"]
mod current_character_tests;

#[cfg(test)]
#[path = "../../tests/unit/world/camera/sc12_rail_tests.rs"]
mod sc12_rail_tests;

#[cfg(test)]
#[path = "../../tests/unit/world/camera/scene_parent_tests.rs"]
mod scene_parent_tests;

#[cfg(test)]
#[path = "../../tests/unit/world/camera/background_detach_tests.rs"]
mod background_detach_tests;

#[cfg(test)]
#[path = "../../tests/unit/world/camera/vibration_tests.rs"]
mod vibration_tests;

#[cfg(test)]
#[path = "../../tests/unit/world/camera/character_position_settle_tests.rs"]
mod character_position_settle_tests;
