//! Debug menu action contract. Commands are consumed at a Run boundary; the
//! recorded pad is the only input to these tools.
use crate::{
    actors::ActorId,
    camera_runtime::CameraLens,
    trigger_entry::StandPose,
    world::{camera::SceneCameraName, clock::TimeParts, pad::PadState},
};

pub const MAP_CHANGE_FLAG: u64 = 1 << 12;
pub const FREE_CAMERA_FLAG: u64 = 1 << 23;
pub const PROCESSING_STATUS_FLAG: u64 = 1 << 8;
pub const HUD_POSITION: [u16; 2] = [420, 8];
pub const HUD_SIZE: [u16; 2] = [16, 16];
pub const HUD_COLOR: u32 = 0x80ff_ffff;
pub const HUD_SHADOW: u32 = 0x8010_1010;

/// Text submitted by the free-camera task before that Run's controls.
#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub enum DebugFreeCameraHud {
    Position {
        eye: [f32; 3],
        target: [f32; 3],
        scene_cut: i32,
        export_number: i32,
    },
    Lens {
        roll: f32,
        zoom: f32,
        focus: f32,
        focus_depth: f32,
    },
}

impl DebugFreeCameraHud {
    /// The game's own labels, punctuation and truncation.
    pub fn lines(self) -> Vec<String> {
        match self {
            Self::Position {
                eye,
                target,
                scene_cut,
                export_number,
            } => vec![
                format!(
                    "Camera({},{},{})",
                    eye[0] as i32, eye[1] as i32, eye[2] as i32
                ),
                format!(
                    "Terget({},{},{})",
                    target[0] as i32, target[1] as i32, target[2] as i32
                ),
                format!("SceneCut({scene_cut},{export_number})"),
            ],
            Self::Lens {
                roll,
                zoom,
                focus,
                focus_depth,
            } => vec![
                format!(
                    "Roll({})",
                    (180.0f32 * roll / f32::from_bits(0x4049_0fdb)) as i32
                ),
                format!("Zoom({})", (100.0f32 * zoom) as i32),
                format!("Focus({})", (100.0f32 * focus) as i32),
                format!("FocusDepth({})", focus_depth as i32),
            ],
        }
    }

    pub fn fold_digest(self, word: &mut dyn FnMut(u32)) {
        match self {
            Self::Position {
                eye,
                target,
                scene_cut,
                export_number,
            } => {
                word(0);
                for value in eye.into_iter().chain(target) {
                    word(value.to_bits());
                }
                word(scene_cut as u32);
                word(export_number as u32);
            }
            Self::Lens {
                roll,
                zoom,
                focus,
                focus_depth,
            } => {
                word(1);
                for value in [roll, zoom, focus, focus_depth] {
                    word(value.to_bits());
                }
            }
        }
    }
}

/// The rotating target marker and the separately shown free-camera text.
#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct DebugFreeCameraFrame {
    pub marker_position: [f32; 3],
    pub marker_quaternion: [f32; 4],
    pub marker_alpha: f32,
    pub hud: Option<DebugFreeCameraHud>,
}

impl DebugFreeCameraFrame {
    pub fn fold_digest(self, word: &mut dyn FnMut(u32)) {
        for value in self
            .marker_position
            .into_iter()
            .chain(self.marker_quaternion)
        {
            word(value.to_bits());
        }
        word(self.marker_alpha.to_bits());
        word(u32::from(self.hud.is_some()));
        if let Some(hud) = self.hud {
            hud.fold_digest(word);
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum DebugClockComponent {
    Day,
    Hour,
    Minute,
    Second,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum DebugMenuCommand {
    ChangeMap(u16),
    ToggleHeroSpeed,
    BeginStandPositions,
    PreviewStandPosition(u8),
    EndStandPositions {
        restore: bool,
    },
    ToggleFreeCamera,
    ToggleWalkFreely,
    ToggleAvoidEnemies,
    SetClockComponent {
        component: DebugClockComponent,
        value: i32,
    },
    StartNewDay,
    SetTimeRunning(bool),
    ToggleShowAllFriends,
    ToggleProcessingStatus,
    LoadScript {
        file: i32,
    },
    ExecuteScript {
        file: i32,
        script: u32,
    },
    /// Give this item as an item event does (window 24, its icon and
    /// "Obtained", the player held throughout), in the overworld only.
    AddItem(u32),
    /// Mod feature `kh2-combo`: Add Item for the `n`th Keyblade row.
    AddKeyblade(u32),
    /// Mod feature `kh2-combo`: sets (true) or clears every story beat's
    /// grant record, so everything is owned or nothing is.
    Kh2GrantRecords(bool),
    /// Mod feature `kh2-combo`: flips the Strong from Start marker.
    Kh2ToggleStrong,
    /// Mod feature `kh2-combo`: Jack's EXP total to the cap, his level kept,
    /// so the next battle's results level him to 99 one level at a time.
    Kh2MaxExperience,
}

/// Add Item's event: window 24 driven step by step as the disc's item
/// events drive it (e.g. 408/4 at 0x3754): START and SET_PARAMETER, wait for
/// a result; OPEN, wait for 1; CLOSE, wait for -1; STOP. One step a Run, as
/// the script's `0x0f` waits between its sends.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct DebugItemEvent {
    pub item: u16,
    pub stage: DebugItemStage,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum DebugItemStage {
    /// START and SET_PARAMETER are sent next.
    Start,
    /// Waiting for the window to publish a result.
    Ready,
    /// Opened; waiting for result 1 (shown and dismissed).
    Shown,
    /// Closed; waiting for result -1, then STOP.
    Closed,
}

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct DebugStandPositions {
    pub selected: u8,
    pub poses: Vec<Option<StandPose>>,
    pub actor: Option<ActorId>,
    pub saved_position: [f32; 3],
    pub saved_yaw: f32,
}

/// The object manager's cached world pose, copied to the painting buffer next Run.
#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct DebugFreeCameraMarker {
    pub position: [f32; 3],
    pub quaternion: [f32; 4],
    pub alpha: f32,
}

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct DebugFreeCamera {
    pub eye: [f32; 3],
    pub target: [f32; 3],
    /// False edits the camera position/target, true edits the lens.
    pub lens_mode: bool,
    pub lens: CameraLens,
    pub source_map: Option<u32>,
    pub source_camera: Option<SceneCameraName>,
    pub repeat: PadState,
    pub export_number: i32,
    /// Raw marker alpha: movement resets it to 2; stable Runs subtract 0.05
    /// past zero.
    pub target_alpha: f32,
    /// Compared by vector length against the last movement.
    pub previous_target: [f32; 3],
    pub previous_eye: [f32; 3],
    pub marker_quaternion: [f32; 4],
    pub cached_marker: DebugFreeCameraMarker,
    pub hud: Option<DebugFreeCameraHud>,
    /// Whether process task 6 was last seen ready (state 4); not the current
    /// frame's state.
    pub last_menu_ready: bool,
}

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct DebugRuntimeState {
    /// Transient debug flags, separate from saved config/event flags.
    pub native_flags: u64,
    pub map_change_pending: Option<u16>,
    pub stand_positions: Option<DebugStandPositions>,
    /// The callback frame explicitly runs its owners, even when it exits.
    pub stand_preview_pending: bool,
    pub free_camera: Option<DebugFreeCamera>,
    /// Add Item's event while it runs; the player is held meanwhile.
    #[serde(default)]
    pub item_event: Option<DebugItemEvent>,
}

impl Default for DebugRuntimeState {
    fn default() -> Self {
        Self {
            // A parameter reset sets bit 8; bits 33, 37 and 46 belong to
            // other owners.
            native_flags: PROCESSING_STATUS_FLAG,
            map_change_pending: None,
            stand_positions: None,
            stand_preview_pending: false,
            free_camera: None,
            item_event: None,
        }
    }
}

impl DebugRuntimeState {
    pub fn is_pristine(&self) -> bool {
        self.native_flags == PROCESSING_STATUS_FLAG
            && self.map_change_pending.is_none()
            && self.stand_positions.is_none()
            && !self.stand_preview_pending
            && self.free_camera.is_none()
    }

    pub fn retained_bytes(&self) -> usize {
        self.stand_positions.as_ref().map_or(0, |stand| {
            stand.poses.capacity() * std::mem::size_of::<Option<StandPose>>()
        })
    }

    pub fn fold_digest(&self, word: &mut dyn FnMut(u32)) {
        word(self.native_flags as u32);
        word((self.native_flags >> 32) as u32);
        word(self.map_change_pending.map_or(u32::MAX, u32::from));
        word(u32::from(self.stand_preview_pending));
        word(u32::from(self.stand_positions.is_some()));
        if let Some(stand) = &self.stand_positions {
            word(u32::from(stand.selected));
            word(stand.actor.map_or(u32::MAX, |id| u32::from(id.index)));
            word(stand.actor.map_or(0, |id| id.generation));
            for value in stand.saved_position {
                word(value.to_bits());
            }
            word(stand.saved_yaw.to_bits());
            word(stand.poses.len() as u32);
            for pose in &stand.poses {
                word(u32::from(pose.is_some()));
                if let Some(pose) = pose {
                    for value in pose.authored.into_iter().chain(pose.rotation) {
                        word(value.to_bits());
                    }
                    word(u32::from(pose.empty));
                }
            }
        }
        word(u32::from(self.free_camera.is_some()));
        if let Some(camera) = &self.free_camera {
            for value in camera.eye.into_iter().chain(camera.target) {
                word(value.to_bits());
            }
            word(u32::from(camera.lens_mode));
            word(camera.source_map.unwrap_or(u32::MAX));
            word(u32::from(camera.source_camera.is_some()));
            if let Some(source) = camera.source_camera {
                word(u32::from(source.selector));
                word(source.cut);
                word(u32::from(source.target));
            }
            let lens = camera.lens;
            for value in [
                lens.roll_214,
                lens.distance_244,
                lens.field_250,
                lens.scale_254,
                lens.scale_258,
                lens.angle_260,
                lens.field_274,
                lens.ratio_27c,
            ]
            .into_iter()
            .chain(lens.viewport_290)
            .chain(lens.viewport_2a0)
            {
                word(value.to_bits());
            }
            word(u32::from(lens.flag_3dd));
            word(u32::from(lens.track_3de));
            word(u32::from(lens.manager_3e0));
            word(u32::from(lens.manager_3e1));
            camera.repeat.fold_window_repeat_digest(word);
            word(camera.export_number as u32);
            word(camera.target_alpha.to_bits());
            for value in camera
                .previous_target
                .into_iter()
                .chain(camera.previous_eye)
                .chain(camera.marker_quaternion)
            {
                word(value.to_bits());
            }
            for value in camera
                .cached_marker
                .position
                .into_iter()
                .chain(camera.cached_marker.quaternion)
            {
                word(value.to_bits());
            }
            word(camera.cached_marker.alpha.to_bits());
            word(u32::from(camera.hud.is_some()));
            if let Some(hud) = camera.hud {
                hud.fold_digest(word);
            }
            word(u32::from(camera.last_menu_ready));
        }
    }
}

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct DebugRuntimeSnapshot {
    pub map: u16,
    pub map_change_pending: bool,
    pub hero_speed_fast: bool,
    pub free_camera: bool,
    pub walk_freely: bool,
    pub avoid_enemies: bool,
    pub show_all_friends: bool,
    pub show_processing_status: bool,
    pub time: TimeParts,
    pub time_running: bool,
    pub script_file: Option<i32>,
    pub stand_positions: Option<DebugStandPositions>,
}
