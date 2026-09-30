//! Game-only settings and an explicit, device-locked controller mapping editor.
use crate::game_actions::{self, ACTIONS, ActionBinding, ActionGroup, PhysicalBinding};
use crate::source_picker::SourceKind;
use serde::{Deserialize, Serialize};
use std::{
    fs, io,
    path::{Path, PathBuf},
};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) enum AspectRatio {
    Standard4x3,
    #[default]
    Wide16x9,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) enum Ps2Button {
    Up,
    Down,
    Left,
    Right,
    Triangle,
    Circle,
    Cross,
    Square,
    L1,
    R1,
    L2,
    R2,
    L3,
    R3,
    Start,
    Select,
}
impl Ps2Button {
    pub(crate) const ALL: [Self; 16] = [
        Self::Up,
        Self::Down,
        Self::Left,
        Self::Right,
        Self::Triangle,
        Self::Circle,
        Self::Cross,
        Self::Square,
        Self::L1,
        Self::R1,
        Self::L2,
        Self::R2,
        Self::L3,
        Self::R3,
        Self::Start,
        Self::Select,
    ];
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) enum Ps2Axis {
    LeftX,
    LeftY,
    RightX,
    RightY,
}
impl Ps2Axis {
    pub(crate) const ALL: [Self; 4] = [Self::LeftX, Self::LeftY, Self::RightX, Self::RightY];
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub(crate) struct ButtonBinding {
    pub target: Ps2Button,
    pub button: Option<usize>,
    #[serde(default)]
    pub hat_direction: Option<u16>,
    /// Older profiles implicitly used hat 0.
    #[serde(default)]
    pub hat_index: usize,
    #[serde(default)]
    pub trigger_axis: Option<usize>,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub(crate) struct AxisBinding {
    pub target: Ps2Axis,
    pub axis: Option<usize>,
    pub invert: bool,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub(crate) struct ControllerProfile {
    pub device_id: String,
    #[serde(default)]
    pub actions: Option<Vec<ActionBinding>>,
    pub buttons: Vec<ButtonBinding>,
    pub axes: Vec<AxisBinding>,
    pub stick_deadzone: f32,
    pub trigger_deadzone: f32,
}
impl ControllerProfile {
    pub(crate) fn unmapped(device_id: String) -> Self {
        Self {
            device_id,
            actions: None,
            buttons: Ps2Button::ALL
                .into_iter()
                .map(|target| ButtonBinding {
                    target,
                    button: None,
                    hat_direction: None,
                    hat_index: 0,
                    trigger_axis: None,
                })
                .collect(),
            axes: Ps2Axis::ALL
                .into_iter()
                .map(|target| AxisBinding {
                    target,
                    axis: None,
                    invert: false,
                })
                .collect(),
            stick_deadzone: 0.15,
            trigger_deadzone: 0.10,
        }
    }
    /// Caller must identify these layouts from supported device identity and capabilities.
    pub(crate) fn built_in(device_id: String, xbox: bool, sony: bool) -> Self {
        let mut p = Self::unmapped(device_id);
        if !xbox && !sony {
            p.actions = Some(game_actions::migrate_controller(&p));
            return p;
        }
        let pairs = if xbox {
            vec![
                (Ps2Button::Cross, 0),
                (Ps2Button::Circle, 1),
                (Ps2Button::Square, 2),
                (Ps2Button::Triangle, 3),
                (Ps2Button::L1, 4),
                (Ps2Button::R1, 5),
                (Ps2Button::Select, 6),
                (Ps2Button::Start, 7),
                (Ps2Button::L3, 8),
                (Ps2Button::R3, 9),
            ]
        } else {
            vec![
                (Ps2Button::Square, 0),
                (Ps2Button::Cross, 1),
                (Ps2Button::Circle, 2),
                (Ps2Button::Triangle, 3),
                (Ps2Button::L1, 4),
                (Ps2Button::R1, 5),
                (Ps2Button::L2, 6),
                (Ps2Button::R2, 7),
                (Ps2Button::Select, 8),
                (Ps2Button::Start, 9),
                (Ps2Button::L3, 10),
                (Ps2Button::R3, 11),
            ]
        };
        for (target, index) in pairs {
            if let Some(binding) = p.buttons.iter_mut().find(|b| b.target == target) {
                binding.button = Some(index);
            }
        }
        for (target, angle) in [
            (Ps2Button::Up, 0),
            (Ps2Button::Right, 9000),
            (Ps2Button::Down, 18000),
            (Ps2Button::Left, 27000),
        ] {
            if let Some(binding) = p.buttons.iter_mut().find(|b| b.target == target) {
                binding.hat_direction = Some(angle);
            }
        }
        for (binding, index) in
            p.axes
                .iter_mut()
                .zip(if xbox { [0, 1, 2, 3] } else { [0, 1, 2, 5] })
        {
            binding.axis = Some(index);
        }
        if let Some(binding) = p.buttons.iter_mut().find(|b| b.target == Ps2Button::L2) {
            binding.trigger_axis = Some(if xbox { 4 } else { 3 });
        }
        if let Some(binding) = p.buttons.iter_mut().find(|b| b.target == Ps2Button::R2) {
            binding.trigger_axis = Some(if xbox { 5 } else { 4 });
        }
        p.actions = Some(game_actions::migrate_controller(&p));
        p
    }
    pub(crate) fn action_bindings(&self) -> std::borrow::Cow<'_, [ActionBinding]> {
        match &self.actions {
            Some(actions) => std::borrow::Cow::Borrowed(actions),
            None => std::borrow::Cow::Owned(game_actions::migrate_controller(self)),
        }
    }
    pub(crate) fn mapped_button_down(
        &self,
        target: Ps2Button,
        buttons: &[bool],
        axes: &[f32],
        hats: &[Option<u16>],
    ) -> bool {
        self.buttons.iter().filter(|b| b.target == target).any(|b| {
            if let Some(index) = b.trigger_axis {
                return axes.get(index).is_some_and(|v| {
                    v.is_finite() && (v.clamp(-1.0, 1.0) + 1.0) * 0.5 > self.trigger_deadzone
                });
            }
            let button = b
                .button
                .and_then(|i| buttons.get(i))
                .copied()
                .unwrap_or(false);
            let hat = b
                .hat_direction
                .zip(hats.get(b.hat_index).copied().flatten())
                .is_some_and(|(wanted, actual)| {
                    let distance = (i32::from(wanted) - i32::from(actual)).unsigned_abs();
                    distance.min(36000 - distance.min(36000)) <= 4500
                });
            hat || button
        })
    }
    pub(crate) fn mapped_pressure(
        &self,
        target: Ps2Button,
        buttons: &[bool],
        axes: &[f32],
        hats: &[Option<u16>],
    ) -> u8 {
        let trigger = self
            .buttons
            .iter()
            .filter(|b| b.target == target)
            .filter_map(|b| b.trigger_axis.and_then(|i| axes.get(i)))
            .filter(|v| v.is_finite())
            .map(|v| ((v.clamp(-1.0, 1.0) + 1.0) * 0.5 * 255.0).round() as u8)
            .max()
            .unwrap_or(0);
        let digital = self.buttons.iter().filter(|b| b.target == target).any(|b| {
            b.button
                .and_then(|i| buttons.get(i))
                .copied()
                .unwrap_or(false)
                || b.hat_direction
                    .zip(hats.get(b.hat_index).copied().flatten())
                    .is_some_and(|(wanted, actual)| {
                        let distance =
                            (i32::from(wanted) - i32::from(actual)).unsigned_abs() % 36000;
                        distance.min(36000 - distance) <= 4500
                    })
        });
        if self.buttons.iter().filter(|b| b.target == target).any(|b| {
            b.trigger_axis
                .and_then(|i| axes.get(i))
                .is_some_and(|v| v.is_finite())
        }) {
            trigger
        } else if digital {
            255
        } else {
            0
        }
    }
    fn raw_axis_value(&self, target: Ps2Axis, raw: &[f32]) -> f32 {
        let Some(binding) = self.axes.iter().find(|b| b.target == target) else {
            return 0.0;
        };
        let value = binding
            .axis
            .and_then(|i| raw.get(i))
            .copied()
            .unwrap_or(0.0);
        if !value.is_finite() {
            return 0.0;
        }
        value.clamp(-1.0, 1.0) * if binding.invert { -1.0 } else { 1.0 }
    }
    pub(crate) fn stick_pair(&self, x: Ps2Axis, y: Ps2Axis, raw: &[f32]) -> [f32; 2] {
        let x = self.raw_axis_value(x, raw);
        let y = self.raw_axis_value(y, raw);
        let magnitude = x.hypot(y);
        let deadzone = if self.stick_deadzone.is_finite() {
            self.stick_deadzone.clamp(0.0, 0.95)
        } else {
            0.15
        };
        if magnitude <= deadzone {
            return [0.0, 0.0];
        }

        let radial = (magnitude.min(1.0) - deadzone) / (1.0 - deadzone);
        let square_edge = x.abs().max(y.abs());
        let scale = radial / square_edge;
        [x * scale, y * scale]
    }
    pub(crate) fn axis_value(&self, target: Ps2Axis, raw: &[f32]) -> f32 {
        let (x, y, index) = match target {
            Ps2Axis::LeftX => (Ps2Axis::LeftX, Ps2Axis::LeftY, 0),
            Ps2Axis::LeftY => (Ps2Axis::LeftX, Ps2Axis::LeftY, 1),
            Ps2Axis::RightX => (Ps2Axis::RightX, Ps2Axis::RightY, 0),
            Ps2Axis::RightY => (Ps2Axis::RightX, Ps2Axis::RightY, 1),
        };
        self.stick_pair(x, y, raw)[index]
    }
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct GameSettings {
    pub binding_version: u32,
    pub binding_revision: u64,
    pub keyboard_actions: Vec<ActionBinding>,
    pub aspect_ratio: AspectRatio,
    pub fullscreen: bool,
    pub selected_device: Option<String>,
    pub profiles: Vec<ControllerProfile>,
    pub remember_boot_source: bool,
    pub boot_source: Option<PathBuf>,
    pub audio_device: Option<String>,
}
impl Default for GameSettings {
    fn default() -> Self {
        Self {
            binding_version: 2,
            binding_revision: 0,
            keyboard_actions: game_actions::keyboard_defaults(),
            aspect_ratio: AspectRatio::Wide16x9,
            fullscreen: false,
            selected_device: None,
            profiles: Vec::new(),
            remember_boot_source: true,
            boot_source: None,
            audio_device: None,
        }
    }
}
impl GameSettings {
    pub(crate) fn load() -> Self {
        crate::config::read_config_path("game-settings.json")
            .and_then(|path| Self::read(&path).ok())
            .unwrap_or_default()
    }
    fn read(path: &Path) -> io::Result<Self> {
        if fs::metadata(path)?.len() > 256 * 1024 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "game settings too large",
            ));
        }
        let mut settings: Self =
            serde_json::from_slice(&fs::read(path)?).map_err(io::Error::other)?;
        if settings
            .boot_source
            .as_ref()
            .is_some_and(|p| p.as_os_str().len() > 4096)
            || settings
                .audio_device
                .as_ref()
                .is_some_and(|s| s.len() > 4096)
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "invalid boot source or audio device length",
            ));
        }
        if !settings.remember_boot_source {
            settings.boot_source = None;
        }
        if settings.profiles.len() > 64 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "too many controller profiles",
            ));
        }
        for p in &mut settings.profiles {
            p.stick_deadzone = if p.stick_deadzone.is_finite() {
                p.stick_deadzone.clamp(0.0, 0.95)
            } else {
                0.15
            };
            p.trigger_deadzone = if p.trigger_deadzone.is_finite() {
                p.trigger_deadzone.clamp(0.0, 0.95)
            } else {
                0.10
            };
            if p.device_id.len() > 4096 || p.buttons.len() > 64 || p.axes.len() > 16 {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "invalid controller profile bounds",
                ));
            }
            for b in &mut p.buttons {
                b.button = b.button.filter(|i| *i < 128);
                b.trigger_axis = b.trigger_axis.filter(|i| *i < 8);
                if b.hat_index >= 4 {
                    b.hat_index = 0;
                    b.hat_direction = None;
                }
                b.hat_direction = b
                    .hat_direction
                    .filter(|a| [0, 9000, 18000, 27000].contains(a));
            }
            for a in &mut p.axes {
                a.axis = a.axis.filter(|i| *i < 8);
            }
        }
        fn valid_bindings(bindings: &[ActionBinding]) -> bool {
            bindings.len() <= game_actions::ACTIONS.len() * 2
                && bindings.iter().all(|b| {
                    b.action.len() <= 64
                        && b.bindings.len() <= 8
                        && b.bindings.iter().all(|p| match p {
                            PhysicalBinding::Key(k) => k.len() <= 64,
                            PhysicalBinding::Button(i) => *i < 128,
                            PhysicalBinding::Hat { index, direction } => {
                                *index < 4 && [0, 9000, 18000, 27000].contains(direction)
                            }
                            PhysicalBinding::Trigger(i)
                            | PhysicalBinding::Axis { index: i, .. }
                            | PhysicalBinding::AxisDirection { index: i, .. } => *i < 8,
                        })
                })
        }
        if !valid_bindings(&settings.keyboard_actions)
            || settings
                .profiles
                .iter()
                .any(|p| p.actions.as_ref().is_some_and(|b| !valid_bindings(b)))
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "invalid action binding bounds",
            ));
        }
        settings.binding_version = 2;
        for p in &mut settings.profiles {
            if p.actions.is_none() {
                p.actions = Some(game_actions::migrate_controller(p));
            }
        }
        // Actions added after a file was saved start at their defaults
        // instead of staying unbound.
        for default in game_actions::keyboard_defaults() {
            if !settings
                .keyboard_actions
                .iter()
                .any(|b| b.action == default.action)
            {
                settings.keyboard_actions.push(default);
            }
        }
        for p in &mut settings.profiles {
            let migrated = game_actions::migrate_controller(p);
            if let Some(actions) = p.actions.as_mut() {
                for default in migrated {
                    if !actions.iter().any(|b| b.action == default.action) {
                        actions.push(default);
                    }
                }
            }
        }
        Ok(settings)
    }
    pub(crate) fn save(&self) -> io::Result<()> {
        let dir = crate::config::config_dir().ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::NotFound,
                "No configuration directory is available",
            )
        })?;
        fs::create_dir_all(&dir)?;
        fs::write(
            dir.join("game-settings.json"),
            serde_json::to_vec_pretty(self).map_err(io::Error::other)?,
        )
    }
    pub(crate) fn selected_profile(&self) -> Option<&ControllerProfile> {
        let id = self.selected_device.as_ref()?;
        self.profiles.iter().find(|p| &p.device_id == id)
    }
    pub(crate) fn remembered_boot_source(&self) -> Option<&Path> {
        self.remember_boot_source
            .then_some(self.boot_source.as_deref())
            .flatten()
    }
}
/// Host supplies only raw readings and stable IDs; no guessed controller layout.
pub(crate) struct ControllerDeviceView {
    pub id: String,
    pub name: String,
    pub buttons: Vec<bool>,
    pub axes: Vec<f32>,
    pub hats: Vec<Option<u16>>,
    pub available_buttons: Vec<usize>,
    pub available_axes: Vec<usize>,
    pub available_hats: Vec<usize>,
    pub connected: bool,
    pub xbox: bool,
    pub sony: bool,
}

pub(crate) struct GameSettingsEditor {
    saved: GameSettings,
    draft: GameSettings,
    open: bool,
    error: String,
    current_boot_source: Option<PathBuf>,
    source_selection_enabled: bool,
    source_request: Option<SourceKind>,
    audio_devices: Vec<String>,
    capture_key: Option<String>,
    captured_key_frame: bool,
    pending_binding: Option<(bool, String, PhysicalBinding, Vec<String>)>,
    pending_reset: Option<ActionGroup>,
    verification_group: Option<ActionGroup>,
}
impl GameSettingsEditor {
    pub(crate) fn new(settings: GameSettings) -> Self {
        Self {
            draft: settings.clone(),
            saved: settings,
            open: false,
            error: String::new(),
            current_boot_source: None,
            source_selection_enabled: false,
            source_request: None,
            audio_devices: Vec::new(),
            capture_key: None,
            captured_key_frame: false,
            pending_binding: None,
            pending_reset: None,
            verification_group: None,
        }
    }
    pub(crate) fn open(&mut self) {
        self.draft = self.saved.clone();
        self.error.clear();
        self.capture_key = None;
        self.pending_binding = None;
        self.pending_reset = None;
        self.source_request = None;
        match lycoris_audio::device::output_device_names() {
            Ok(names) => self.audio_devices = names,
            Err(error) => self.error = format!("Audio outputs could not be listed: {error}"),
        }
        self.open = true;
    }
    pub(crate) fn set_verification_group(&mut self, group: ActionGroup) {
        self.verification_group = Some(group);
    }
    pub(crate) fn capturing(&self) -> bool {
        self.capture_key.is_some()
    }
    pub(crate) fn capture_keyboard(&mut self, code: String) {
        if let Some(action) = self.capture_key.take() {
            self.captured_key_frame = true;
            self.request_binding(true, action, Some(PhysicalBinding::Key(code)));
        }
    }
    fn request_binding(
        &mut self,
        keyboard: bool,
        action: String,
        binding: Option<PhysicalBinding>,
    ) {
        self.pending_reset = None;
        let target = if keyboard {
            Some(&mut self.draft.keyboard_actions)
        } else {
            self.draft
                .selected_device
                .as_ref()
                .and_then(|id| self.draft.profiles.iter_mut().find(|p| &p.device_id == id))
                .and_then(|p| p.actions.as_mut())
        };
        if let Some(target) = target {
            if let Err(conflicts) = game_actions::assign(target, &action, binding.clone(), false) {
                if let Some(binding) = binding {
                    self.pending_binding = Some((keyboard, action, binding, conflicts));
                }
            } else {
                self.draft.binding_revision = self.draft.binding_revision.wrapping_add(1);
            }
        }
    }
    pub(crate) fn is_open(&self) -> bool {
        self.open
    }
    pub(crate) fn set_boot_source(&mut self, path: Option<PathBuf>) {
        self.current_boot_source = path;
    }
    pub(crate) fn set_source_selection_enabled(&mut self, enabled: bool) {
        self.source_selection_enabled = enabled;
    }
    pub(crate) fn take_source_request(&mut self) -> Option<SourceKind> {
        self.source_request.take()
    }
    pub(crate) fn draft_settings(&self) -> &GameSettings {
        &self.draft
    }
    fn cancel(&mut self) {
        self.draft = self.saved.clone();
        self.source_request = None;
        self.open = false;
    }
    pub(crate) fn show(
        &mut self,
        ctx: &egui::Context,
        devices: &[ControllerDeviceView],
    ) -> Option<GameSettings> {
        if !self.open {
            return None;
        }
        let captured_key_frame = std::mem::take(&mut self.captured_key_frame);
        if !captured_key_frame
            && self.capture_key.is_none()
            && self.pending_binding.is_none()
            && ctx.input(|i| i.key_pressed(egui::Key::Escape))
        {
            self.cancel();
            return None;
        }
        let previous_device = self.draft.selected_device.clone();
        let mut open = true;
        let mut save = false;
        let mut cancel = false;
        let mut source_request = None;
        egui::Window::new("Game settings").open(&mut open).default_width(620.0).show(ctx, |ui| {
            ui.checkbox(&mut self.draft.remember_boot_source,"Remember boot image or game folder");
            let source = self.current_boot_source.as_ref().or(self.draft.boot_source.as_ref());
            ui.label(source.map(|p| format!("Boot source: {}",p.display())).unwrap_or_else(|| "No boot source selected".into()));
            if ui.button("Clear remembered boot source").clicked() { self.draft.remember_boot_source = false; self.draft.boot_source = None; }
            ui.add_enabled_ui(self.source_selection_enabled, |ui| {
                ui.horizontal(|ui| {
                    if ui.button("Load Game").clicked() {
                        source_request = Some(SourceKind::Iso);
                        save = true;
                    }
                    if ui.button("Load Folder").clicked() {
                        source_request = Some(SourceKind::Folder);
                        save = true;
                    }
                });
            });
            ui.separator();
            egui::ComboBox::from_id_salt("game-audio-output").selected_text(self.draft.audio_device.as_deref().unwrap_or("System default audio output")).show_ui(ui,|ui| {
                ui.selectable_value(&mut self.draft.audio_device,None,"System default audio output");
                for name in &self.audio_devices { ui.selectable_value(&mut self.draft.audio_device,Some(name.clone()),name); }
            });
            ui.small("Audio output changes apply on the next boot.");
            ui.separator();
            ui.horizontal(|ui| {
                ui.label("Aspect ratio");
                ui.selectable_value(&mut self.draft.aspect_ratio, AspectRatio::Wide16x9, "16:9");
                ui.selectable_value(&mut self.draft.aspect_ratio, AspectRatio::Standard4x3, "4:3");
                ui.checkbox(&mut self.draft.fullscreen, "Fullscreen");
            });
            ui.separator();
            let selected = self.draft.selected_device.as_ref().and_then(|id| devices.iter().find(|d| &d.id == id));
            let title = selected.map(|d| d.name.as_str()).unwrap_or(if self.draft.selected_device.is_some() { "Selected device disconnected" } else { "No controller selected" });
            egui::ComboBox::from_id_salt("game-controller").selected_text(title).show_ui(ui, |ui| {
                ui.selectable_value(&mut self.draft.selected_device, None, "No controller");
                for device in devices { ui.selectable_value(&mut self.draft.selected_device, Some(device.id.clone()), &device.name); }
            });
            ui.small("The selected device stays locked when disconnected. Select another device explicitly to change it.");
            let raw = self.draft.selected_device.as_ref().and_then(|id|devices.iter().find(|d| &d.id==id && d.connected));
            if let Some(id) = self.draft.selected_device.clone() {
                if !self.draft.profiles.iter().any(|p| p.device_id==id) { self.draft.profiles.push(ControllerProfile::built_in(id.clone(),raw.is_some_and(|d|d.xbox),raw.is_some_and(|d|d.sony))); }
                let profile=self.draft.profiles.iter_mut().find(|p|p.device_id==id).unwrap();
                if profile.actions.is_none() { profile.actions=Some(game_actions::migrate_controller(profile)); }
                ui.add(egui::Slider::new(&mut profile.stick_deadzone,0.0..=0.95).text("Stick deadzone"));
                ui.add(egui::Slider::new(&mut profile.trigger_deadzone,0.0..=0.95).text("Trigger deadzone"));
            }
            if let Some(id)=&self.capture_key { ui.label(format!("Press a keyboard key for {}",game_actions::action(id).map_or(id.as_str(),|a|a.label))); }
            if self.capture_key.is_some() && ui.button("Cancel key capture").clicked(){self.capture_key=None;}
            let mut request=None;
            egui::ScrollArea::vertical().max_height(420.0).show(ui,|ui|{
                for group in ActionGroup::ALL {
                    egui::CollapsingHeader::new(group.label()).default_open(group==self.verification_group.unwrap_or(ActionGroup::Overworld)).show(ui,|ui|{
                        if ui.button(format!("Reset {} bindings",group.label())).clicked() {self.pending_reset=Some(group);self.capture_key=None;self.pending_binding=None;}
                        for action in ACTIONS.iter().filter(|a|a.group==group) {
                            ui.push_id(action.id,|ui|{ ui.label(action.label);
                                ui.horizontal(|ui|{
                                    let keyboard=self.draft.keyboard_actions.iter().find(|b|b.action==action.id).map(|b|b.bindings.iter().map(PhysicalBinding::label).collect::<Vec<_>>().join(", ")).unwrap_or_default();
                                    if action.axis.is_none() {
                                        if ui.button(if keyboard.is_empty(){"Keyboard: unassigned".into()}else{format!("Keyboard: {keyboard}")}).clicked(){self.capture_key=Some(action.id.into());self.pending_binding=None;self.pending_reset=None;}
                                        if ui.small_button("Clear key").clicked(){request=Some((true,action.id.to_owned(),None));}
                                    }
                                    let binding=self.draft.selected_profile().and_then(|p|p.actions.as_ref()).and_then(|bs|bs.iter().find(|b|b.action==action.id)).map(|b|b.bindings.clone()).unwrap_or_default();
                                    let label=binding.iter().map(PhysicalBinding::label).collect::<Vec<_>>().join(", ");
                                    if self.draft.selected_device.is_some(){
                                        egui::ComboBox::from_id_salt("controller-binding").selected_text(if label.is_empty(){"Controller: unassigned".into()}else{label}).show_ui(ui,|ui|{
                                            if ui.selectable_label(binding.is_empty(),"Unassigned").clicked(){request=Some((false,action.id.into(),None));}
                                            if let Some(raw)=raw {
                                                let mut choices=vec![];
                                                if action.axis.is_none(){for i in &raw.available_buttons{choices.push(PhysicalBinding::Button(*i));}for index in &raw.available_hats{for direction in [0,9000,18000,27000]{choices.push(PhysicalBinding::Hat{index:*index,direction});}}}
                                                for index in &raw.available_axes{if action.axis.is_some(){for invert in [false,true]{choices.push(PhysicalBinding::Axis{index:*index,invert});}}else{choices.push(PhysicalBinding::Trigger(*index));for positive in [false,true]{choices.push(PhysicalBinding::AxisDirection{index:*index,positive});}}}
                                                for choice in choices {if ui.selectable_label(binding.contains(&choice),choice.label()).clicked(){request=Some((false,action.id.into(),Some(choice)));}}
                                            }
                                        });
                                    }
                                });
                            });
                        }
                    });
                }
            });
            if let Some((keyboard,action,binding))=request {self.request_binding(keyboard,action,binding);}
            if let Some(group)=self.pending_reset {
                ui.label(format!("Reset {} to defaults? This replaces any conflicting bindings in other active sections.",group.label()));
                ui.horizontal(|ui|{
                    if ui.button("Reset and replace conflicts").clicked(){
                        reset_section(&mut self.draft.keyboard_actions,&game_actions::keyboard_defaults(),group);
                        if let Some(id)=self.draft.selected_device.clone(){if let Some(profile)=self.draft.profiles.iter_mut().find(|p|p.device_id==id){let defaults=game_actions::migrate_controller(&ControllerProfile::built_in(id,raw.is_some_and(|d|d.xbox),raw.is_some_and(|d|d.sony)));if let Some(bindings)=&mut profile.actions{reset_section(bindings,&defaults,group);}}}
                        self.draft.binding_revision=self.draft.binding_revision.wrapping_add(1);self.pending_reset=None;
                    }
                    if ui.button("Keep section bindings").clicked(){self.pending_reset=None;}
                });
            }
            if let Some((keyboard,action,binding,conflicts))=self.pending_binding.clone(){
                ui.colored_label(egui::Color32::YELLOW,format!("{} is also assigned to {} in an active context.",binding.label(),conflicts.iter().map(|id|game_actions::action(id).map_or(id.as_str(),|a|a.label)).collect::<Vec<_>>().join(", ")));
                ui.horizontal(|ui|{
                    if ui.button("Replace conflicting bindings").clicked(){
                        let target=if keyboard{Some(&mut self.draft.keyboard_actions)}else{self.draft.selected_device.as_ref().and_then(|id|self.draft.profiles.iter_mut().find(|p|&p.device_id==id)).and_then(|p|p.actions.as_mut())};
                        if let Some(target)=target{let _=game_actions::assign(target,&action,Some(binding),true);self.draft.binding_revision=self.draft.binding_revision.wrapping_add(1);}self.pending_binding=None;
                    }
                    if ui.button("Keep existing bindings").clicked(){self.pending_binding=None;}
                });
            }
            if !self.error.is_empty() { ui.colored_label(egui::Color32::LIGHT_RED, &self.error); }
            ui.separator();
            ui.horizontal(|ui| { save |= ui.button("Save").clicked(); cancel = ui.button("Cancel").clicked(); if ui.button("Reset all settings to defaults").clicked() { let revision=self.draft.binding_revision.wrapping_add(1);self.draft = GameSettings::default();self.draft.binding_revision=revision;self.capture_key=None;self.pending_binding=None;self.pending_reset=None; } });
        });
        if self.draft.selected_device != previous_device {
            self.draft.binding_revision = self.draft.binding_revision.wrapping_add(1);
        }
        self.open = open && !cancel;
        if !self.open {
            self.cancel();
        }
        if save
            && self.open
            && !captured_key_frame
            && self.pending_binding.is_none()
            && self.pending_reset.is_none()
            && self.capture_key.is_none()
        {
            self.draft.boot_source = if self.draft.remember_boot_source {
                self.current_boot_source
                    .clone()
                    .or(self.draft.boot_source.clone())
            } else {
                None
            };
            match self.draft.save() {
                Ok(()) => {
                    self.saved = self.draft.clone();
                    self.source_request = source_request;
                    self.open = false;
                    return Some(self.saved.clone());
                }
                Err(error) => self.error = error.to_string(),
            }
        }
        None
    }
}

fn reset_section(
    bindings: &mut Vec<ActionBinding>,
    defaults: &[ActionBinding],
    group: ActionGroup,
) {
    for binding in bindings
        .iter_mut()
        .filter(|b| game_actions::action(&b.action).is_some_and(|a| a.group == group))
    {
        binding.bindings.clear();
    }
    for default in defaults
        .iter()
        .filter(|b| game_actions::action(&b.action).is_some_and(|a| a.group == group))
    {
        for physical in &default.bindings {
            let found = game_actions::conflicts(bindings, &default.action, physical);
            for binding in bindings.iter_mut().filter(|b| found.contains(&b.action)) {
                binding.bindings.retain(|p| !physical.overlaps(p));
            }
        }
        if let Some(binding) = bindings.iter_mut().find(|b| b.action == default.action) {
            *binding = default.clone();
        } else {
            bindings.push(default.clone());
        }
    }
}

#[cfg(test)]
#[path = "../tests/unit/game_settings/tests.rs"]
mod tests;
