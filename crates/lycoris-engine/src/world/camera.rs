use crate::camera_runtime::{
    AuthoredLens, CameraDiagnostic, CameraFrame, CameraLens, CameraRequest, CameraSystem,
    CapturedObject, DisplayMode, MatrixRows, MoveRecord, PosePair, SceneObject, TickInput,
    WIDESCREEN_CONFIG_BIT,
};
use crate::placement::Vector3;

pub const DEFAULT_SCREEN: [i16; 2] = [576, 416];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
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
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SceneCameraName {
    pub selector: u8,

    pub cut: u32,

    pub target: bool,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BoundSceneLens {
    pub name: SceneCameraName,
    pub lens: AuthoredLens,
    /// The Run the binding happened on, as the world's tick counter reads it.
    pub tick: u64,
}

#[derive(Debug, Clone, Copy, PartialEq)]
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
}

/// A source that answers positions only — what a session with a scene graph but
/// no archive-side camera records has, and what every pre-lens caller was.
pub struct PositionsOnly<F>(pub F);

impl<F: FnMut(SceneCameraName) -> Option<[f32; 3]>> CameraSceneSource for PositionsOnly<F> {
    fn object(&mut self, name: SceneCameraName) -> Option<[f32; 3]> {
        (self.0)(name)
    }
    fn lens(&mut self, _: SceneCameraName) -> Option<AuthoredLens> {
        None
    }
}

pub struct CameraScene<'a> {
    pub source: &'a mut dyn CameraSceneSource,
    pub screen: [i16; 2],
}

/// The session's camera: the ported system plus the state a session must hold
/// for it — which character the capture named, and what the last Run produced.
#[derive(Debug, Clone, PartialEq)]
pub struct SessionCamera {
    pub system: CameraSystem,

    pub(super) scene_map: Option<u32>,
    pub(super) selected_camera: Option<SceneCameraName>,
    pub(super) selected_target: Option<SceneCameraName>,
    pub(super) parent_target: Option<SceneCameraName>,
    pub(super) fallback_target: SceneObject,

    pub capture_character: Option<(u16, u16)>,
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
            system: CameraSystem::new(),
            scene_map: None,
            selected_camera: None,
            selected_target: None,
            parent_target: None,
            fallback_target: SceneObject {
                position: [0.0, 0.0, 1000.0],
                ..SceneObject::default()
            },
            capture_character: None,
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
        self.system.clear_mode();
        self.reset_scene_objects();
        self.native_rail_init();
    }

    pub(crate) fn fold_rail_digest(&self, word: &mut dyn FnMut(u32)) {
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
        }
    }

    pub fn reset_scene_objects(&mut self) {
        self.selected_camera = None;
        self.selected_target = None;
        self.parent_target = None;
        // A new FSS generation cannot retain pointers into the replaced tree.
        let _ = self.system.bind_camera_target(false);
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
    pub fn apply(
        &mut self,
        request: CameraRequest,
        scene: &mut CameraScene<'_>,
        rail_available: bool,
    ) -> CameraOutcome {
        match request {
            CameraRequest::SelectCamera { selector, cut } => {
                let name = SceneCameraName {
                    selector: selector as u8,
                    cut,
                    target: false,
                };

                let same_object = self.selected_camera == Some(name);
                let object = (!same_object)
                    .then(|| scene.source.local_object(name))
                    .flatten();
                let position = object
                    .map(|object| object.position)
                    .or_else(|| (!same_object).then(|| scene.source.object(name)).flatten());

                let authored = if cut == 0 {
                    None
                } else {
                    scene.source.lens(name)
                };

                let lens = (!same_object).then(|| match authored {
                    Some(lens) => CameraLens::from_authored(scene.screen, lens),
                    None => CameraLens::background_defaults(scene.screen[0], scene.screen[1]),
                });

                self.system.select_camera(lens, position);
                self.parent_target = None;
                if let Some(object) = object {
                    self.system.set_camera_object(object);
                }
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
                if position.is_none() && !same_object {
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
                let object = (!same_object)
                    .then(|| scene.source.local_object(name))
                    .flatten();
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
                            ..SceneObject::default()
                        })
                    }
                });
                self.system.select_target_object(
                    object,
                    position,
                    self.selected_target == selected,
                );
                if reuse_parent {
                    self.system.restore_parent_as_target();
                }
                self.selected_target = selected;
                if position.is_none() && !same_object {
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
                if self
                    .system
                    .move_camera_rail(rail_available, duration)
                    .is_err()
                {
                    return CameraOutcome::Unowned(
                        "native rail start has an unqualified nonfinite duration",
                    );
                }
                if rail_available {
                    self.rail_current = None;
                    self.rail_solve = None;
                    self.rail_forced = None;
                    self.rail_landscape_duration_pending = true;
                    self.rail_transition = None;
                }
                if restart {
                    self.rail_frame = 0.0;
                }
                self.rail_duration = duration;
                self.rail_switch_duration = -1.0;
                if rail_available {
                    CameraOutcome::Applied
                } else {
                    CameraOutcome::Reported(CameraDiagnostic::RailPoseUnavailable)
                }
            }
            CameraRequest::CharacterPositionMode => {
                self.system.set_character_position_mode();
                CameraOutcome::Applied
            }
            CameraRequest::BindCameraTarget(bind) => match self.system.bind_camera_target(bind) {
                Ok(()) => {
                    self.parent_target = if bind { self.selected_target } else { None };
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
            CameraRequest::PlayAnimation { .. } => {
                CameraOutcome::Reported(CameraDiagnostic::AnimationPoseUnavailable)
            }
            CameraRequest::MoveCamera {
                kind,
                flags,
                offset_mode,
                source,
                frames,
                offset,
                destination,
                // Source selector 3's node was resolved into `destination` by
                // the session before this call (`World::resolve_camera_node`);
                // an unresolved one arrives as `None` and takes the same
                // "armed at the current value" arm every other miss takes.
                node: _,
            } => {
                let name = SceneCameraName {
                    selector: source.0,
                    cut: 0,
                    target: kind as usize == 1,
                };

                let (base, unresolved) = match destination.or_else(|| scene.source.object(name)) {
                    Some(world) => (world, false),
                    None => (self.system.current_value(kind), true),
                };
                let mut world = base;
                if offset_mode != 0
                    && let Some(offset) = offset
                {
                    for (lane, value) in world.iter_mut().enumerate() {
                        *value += offset.get(lane).copied().unwrap_or_default();
                    }
                }

                let record = MoveRecord::position(
                    [
                        world[0] as i32 as i16,
                        world[1] as i32 as i16,
                        world[2] as i32 as i16,
                    ],
                    frames,
                );
                self.system.move_camera_etc(kind, flags, &[record]);
                if unresolved {
                    CameraOutcome::SceneUnresolved(name)
                } else {
                    CameraOutcome::Applied
                }
            }
            CameraRequest::CaptureTarget {
                coefficient,
                character,
                variant,
            } => {
                self.system.arm_capture(coefficient);
                self.capture_character =
                    (coefficient != 0.0 && character != 0).then_some((character, variant));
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
        animation: Option<PosePair>,
    ) -> TickInput {
        TickInput {
            sync_count: sync,
            screen: DEFAULT_SCREEN,
            display_mode: option.display_mode(),
            capture_source: capture,
            rail,
            animation,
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
        animation: Option<PosePair>,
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
