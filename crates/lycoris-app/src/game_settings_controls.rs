//! Shared controls editing, capture and conflict model. No drawing or host I/O.
use super::{
    ACTIONS, ActionBinding, ActionGroup, BindingSource, ControllerDeviceView, ControllerProfile,
    ControlsMode, DeviceKind, GameSettings, PhysicalBinding, Ps2Mapping, Ps2Target, game_actions,
    inherited_actions, valid_physical,
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum BindingEditTarget {
    Simple(Ps2Target),
    Advanced(String),
}
impl BindingEditTarget {
    pub(crate) fn label(&self) -> String {
        match self {
            Self::Simple(target) => target.label(),
            Self::Advanced(id) => {
                game_actions::action(id).map_or_else(|| id.clone(), |a| a.label.into())
            }
        }
    }
}
#[derive(Clone, Debug)]
pub(crate) struct ControlsBindingRow {
    pub target: BindingEditTarget,
    pub label: String,
    pub controller: String,
    pub keyboard: String,
    pub controller_inherited: bool,
    pub keyboard_inherited: bool,
    pub controller_editable: bool,
    pub keyboard_editable: bool,
    pub controller_active: bool,
    pub keyboard_active: bool,
}
#[derive(Clone, Debug)]
pub(crate) struct BindingCapture {
    pub target: BindingEditTarget,
    pub source: BindingSource,
    pub append: bool,
    pub digital_axis_positive: Option<bool>,
}
#[derive(Clone, Debug)]
pub(crate) struct BindingConflict {
    pub target: BindingEditTarget,
    pub source: BindingSource,
    pub binding: PhysicalBinding,
    pub conflicts: Vec<BindingEditTarget>,
    pub append: bool,
}
/// Presentation-independent behavior only. The supplied settings draft remains
/// owned by the combined session; no graphics, device I/O or persistence occurs.
#[derive(Default)]
pub(crate) struct ControlsEditor {
    capture: Option<BindingCapture>,
    pending_conflict: Option<BindingConflict>,
    capture_armed: bool,
    release_pending: bool,
    keys_neutral: bool,
    observed_keys: Vec<String>,
    capture_baseline: Vec<f32>,
    pub error: String,
}
impl ControlsEditor {
    pub(crate) fn new() -> Self {
        Self {
            keys_neutral: true,
            ..Self::default()
        }
    }
    pub(crate) fn physical_choices(
        &self,
        device: &ControllerDeviceView,
        analog: bool,
    ) -> Vec<PhysicalBinding> {
        physical_choices(device, analog)
    }
    pub(crate) fn capturing(&self) -> bool {
        self.capture.is_some()
    }
    pub(crate) fn capture(&self) -> Option<&BindingCapture> {
        self.capture.as_ref()
    }
    pub(crate) fn pending_conflict(&self) -> Option<&BindingConflict> {
        self.pending_conflict.as_ref()
    }
    pub(crate) fn waiting_for_release(&self) -> bool {
        self.release_pending || (self.capturing() && !self.capture_armed)
    }
    pub(crate) fn blocks_close(&self) -> bool {
        self.capturing() || self.pending_conflict.is_some() || self.release_pending
    }
    pub(crate) fn require_release(&mut self) {
        self.release_pending = true;
        self.capture_armed = false;
    }
    pub(crate) fn observe_keys(&mut self, keys: &[String]) {
        self.observed_keys = keys.to_vec();
        self.observe_keyboard_neutral(keys.is_empty());
    }
    pub(crate) fn observe_keyboard_neutral(&mut self, neutral: bool) {
        self.keys_neutral = neutral;
    }
    pub(crate) fn cancel_capture(&mut self) {
        self.capture = None;
        self.pending_conflict = None;
        self.require_release();
    }
    pub(crate) fn begin_capture(
        &mut self,
        target: BindingEditTarget,
        source: BindingSource,
        append: bool,
    ) {
        self.error.clear();
        self.capture_baseline.clear();
        self.pending_conflict = None;
        self.capture = Some(BindingCapture {
            target,
            source,
            append,
            digital_axis_positive: None,
        });
        self.require_release();
    }
    /// Axis key pairs are explicit: negative/positive produce -1/+1 and two
    /// simultaneously pressed opposite keys produce zero.
    pub(crate) fn begin_axis_key_capture(&mut self, action: String, positive: bool) {
        self.begin_capture(
            BindingEditTarget::Advanced(action),
            BindingSource::Keyboard,
            false,
        );
        if let Some(capture) = &mut self.capture {
            capture.digital_axis_positive = Some(positive);
        }
    }
    pub(crate) fn capture_keyboard(&mut self, settings: &mut GameSettings, code: String) -> bool {
        if code == "Escape" {
            self.cancel_capture();
            return false;
        }
        let Some(capture) = self
            .capture
            .clone()
            .filter(|c| c.source == BindingSource::Keyboard && self.capture_armed)
        else {
            return false;
        };
        let mut physical = PhysicalBinding::Key(code.clone());
        if let BindingEditTarget::Advanced(id) = &capture.target {
            if game_actions::action(id).is_some_and(|a| a.axis.is_some()) {
                let Some(positive) = capture.digital_axis_positive else {
                    self.error = "Choose the negative or positive digital stick direction before capturing a key".into();
                    self.capture = None;
                    self.require_release();
                    return false;
                };
                let (existing, _) = settings.action_assignment(id, BindingSource::Keyboard);
                let (mut negative_key, mut positive_key) = existing
                    .into_iter()
                    .find_map(|p| match p {
                        PhysicalBinding::DigitalAxis { negative, positive } => {
                            Some((negative, positive))
                        }
                        _ => None,
                    })
                    .unwrap_or((None, None));
                if positive {
                    positive_key = Some(code);
                } else {
                    negative_key = Some(code);
                }
                physical = PhysicalBinding::DigitalAxis {
                    negative: negative_key,
                    positive: positive_key,
                };
            }
        }
        self.capture = None;
        let changed = self.assign(
            settings,
            capture.target,
            capture.source,
            Some(physical),
            capture.append,
        );
        self.require_release();
        changed
    }
    pub(crate) fn poll_capture(
        &mut self,
        settings: &mut GameSettings,
        devices: &[ControllerDeviceView],
    ) -> bool {
        let device = settings
            .selected_device
            .as_ref()
            .and_then(|id| devices.iter().find(|d| &d.id == id && d.connected));
        if self
            .capture
            .as_ref()
            .is_some_and(|c| c.source == BindingSource::Controller)
            && device.is_none()
        {
            self.capture = None;
            self.pending_conflict = None;
            self.require_release();
            self.error =
                "Controller disconnected. Reconnect it or choose another device; Escape cancels."
                    .into();
            return false;
        }
        let neutral = self.keys_neutral
            && device.is_none_or(|device| device_neutral(device, &self.capture_baseline));
        if self.release_pending {
            if !neutral {
                return false;
            }
            self.release_pending = false;
            self.capture_baseline = device.map(|d| d.axes.clone()).unwrap_or_default();
            // Neutral is consumed: a capture cannot also accept the sample
            // which opened/armed it.
            self.capture_armed = self.capture.is_some();
            return false;
        }
        if self.capture.is_none() {
            return false;
        }
        if !self.capture_armed {
            if neutral {
                self.capture_armed = true;
            }
            return false;
        }
        let Some(capture) = self
            .capture
            .clone()
            .filter(|c| c.source == BindingSource::Controller)
        else {
            return false;
        };
        let Some(device) = device else {
            return false;
        };
        let analog = match &capture.target {
            BindingEditTarget::Simple(Ps2Target::Axis(_)) => true,
            BindingEditTarget::Advanced(id) => {
                game_actions::action(id).is_some_and(|a| a.axis.is_some())
            }
            _ => false,
        };
        for index in &device.available_axes {
            if device.kind == DeviceKind::Generic
                && device
                    .axes
                    .get(*index)
                    .is_some_and(|v| v.is_finite() && v.abs() < 0.20)
                && self
                    .capture_baseline
                    .get(*index)
                    .is_some_and(|v| v.abs() > 0.55)
            {
                self.capture_baseline[*index] = device.axes[*index];
            }
        }
        let binding = capture_physical(device, analog, &self.capture_baseline);
        let Some(binding) = binding else {
            return false;
        };
        self.capture = None;
        let changed = self.assign(
            settings,
            capture.target,
            capture.source,
            Some(binding),
            capture.append,
        );
        self.require_release();
        changed
    }
    pub(crate) fn select_device(
        &mut self,
        settings: &mut GameSettings,
        device: Option<&ControllerDeviceView>,
    ) -> bool {
        let id = device.map(|d| d.id.clone());
        if settings.controls_initialized
            && settings.selected_device == id
            && device.is_none_or(|d| settings.profiles.iter().any(|p| p.device_id == d.id))
        {
            return false;
        }
        settings.selected_device = id;
        settings.controls_initialized = true;
        self.capture_baseline.clear();
        if let Some(device) = device {
            if !settings.profiles.iter().any(|p| p.device_id == device.id) {
                settings
                    .profiles
                    .push(profile_with_keyboard_preferences(settings, device));
            }
        }
        self.capture = None;
        self.pending_conflict = None;
        self.require_release();
        self.error.clear();
        settings.binding_revision = settings.binding_revision.wrapping_add(1);
        true
    }
    pub(crate) fn set_mode(&mut self, settings: &mut GameSettings, mode: ControlsMode) -> bool {
        if mode == settings.controls_mode() {
            return false;
        }
        if mode == ControlsMode::Simple && settings.controls_base().is_none() {
            self.error = "This migrated profile has no base PS2 mapping. Choose a base preset or edit it explicitly; Advanced overrides are retained.".into();
            return false;
        }
        if let Some(profile) = settings.selected_profile_mut() {
            profile.mode = mode;
        } else {
            settings.keyboard_mode = mode;
        }
        settings.binding_revision = settings.binding_revision.wrapping_add(1);
        self.capture = None;
        self.pending_conflict = None;
        self.require_release();
        true
    }
    pub(crate) fn choose_base_preset(
        &mut self,
        settings: &mut GameSettings,
        device: Option<&ControllerDeviceView>,
    ) {
        settings.controls_initialized = true;
        if let Some(id) = settings.selected_device.clone() {
            if !settings.profiles.iter().any(|p| p.device_id == id) {
                let profile = device
                    .filter(|d| d.id == id)
                    .map(|d| profile_with_keyboard_preferences(settings, d))
                    .unwrap_or_else(|| {
                        let mut profile = ControllerProfile::unmapped(id);
                        profile.mode = settings.keyboard_mode;
                        profile.keyboard_overrides = settings.keyboard_actions.clone();
                        profile
                    });
                settings.profiles.push(profile);
            }
        }
        if let Some(profile) = settings.selected_profile_mut() {
            let preset = device
                .filter(|d| d.id == profile.device_id)
                .map(ControllerProfile::for_device);
            profile.base_mapping = preset
                .and_then(|p| p.base_mapping)
                .or_else(|| Some(Ps2Mapping::keyboard_default()));
        } else {
            settings.keyboard_base = Some(Ps2Mapping::keyboard_default());
        }
        settings.binding_revision = settings.binding_revision.wrapping_add(1);
        self.require_release();
    }
    pub(crate) fn assign(
        &mut self,
        settings: &mut GameSettings,
        target: BindingEditTarget,
        source: BindingSource,
        binding: Option<PhysicalBinding>,
        append: bool,
    ) -> bool {
        self.error.clear();
        if let Some(physical) = &binding {
            if !valid_physical(physical) {
                self.error = "Invalid physical input".into();
                return false;
            }
            if source == BindingSource::Keyboard
                && PhysicalBinding::Key("Escape".into()).overlaps(physical)
            {
                self.error =
                    "Escape is reserved for keyboard recovery and capture cancellation".into();
                return false;
            }
            if source == BindingSource::Keyboard
                && matches!(target, BindingEditTarget::Simple(_))
                && inherited_actions(None, BindingSource::Keyboard)
                    .iter()
                    .any(|a| a.bindings.iter().any(|p| p.overlaps(physical)))
            {
                self.error = "Application recovery shortcuts are reserved in Simple mode. Edit application actions in Advanced.".into();
                return false;
            }
            let conflicts = self.find_conflicts(settings, &target, source, physical);
            if !conflicts.is_empty() {
                self.pending_conflict = Some(BindingConflict {
                    target,
                    source,
                    binding: physical.clone(),
                    conflicts,
                    append,
                });
                return false;
            }
        }
        self.apply_assignment(settings, &target, source, binding, append)
    }
    fn find_conflicts(
        &self,
        settings: &GameSettings,
        target: &BindingEditTarget,
        source: BindingSource,
        physical: &PhysicalBinding,
    ) -> Vec<BindingEditTarget> {
        match target {
            BindingEditTarget::Simple(target) => {
                let Some(base) = settings.controls_base() else {
                    return Vec::new();
                };
                Ps2Target::all()
                    .into_iter()
                    .filter(|other| {
                        other != target
                            && match (source, other) {
                                (BindingSource::Keyboard, Ps2Target::Axis(_))
                                | (BindingSource::Controller, Ps2Target::AxisDirection { .. }) => {
                                    false
                                }
                                _ => true,
                            }
                    })
                    .filter(|other| {
                        base.binding(*other, source)
                            .is_some_and(|p| p.overlaps(physical))
                    })
                    .map(BindingEditTarget::Simple)
                    .collect()
            }
            BindingEditTarget::Advanced(id) => {
                let effective = self.effective_actions(settings, source);
                game_actions::conflicts(&effective, id, physical)
                    .into_iter()
                    .map(BindingEditTarget::Advanced)
                    .collect()
            }
        }
    }
    fn effective_actions(
        &self,
        settings: &GameSettings,
        source: BindingSource,
    ) -> Vec<ActionBinding> {
        let mut actions = inherited_actions(settings.controls_base(), source);
        for custom in settings.overrides(source) {
            if let Some(row) = actions.iter_mut().find(|a| a.action == custom.action) {
                *row = custom.clone();
            } else {
                actions.push(custom.clone());
            }
        }
        actions
    }
    fn apply_assignment(
        &mut self,
        settings: &mut GameSettings,
        target: &BindingEditTarget,
        source: BindingSource,
        binding: Option<PhysicalBinding>,
        append: bool,
    ) -> bool {
        match target {
            BindingEditTarget::Simple(target) => {
                let Some(base) = settings.controls_base_mut() else {
                    self.error = "Choose a base PS2 preset before editing Simple mappings".into();
                    return false;
                };
                if let Err(error) = base.assign(*target, source, binding) {
                    self.error = error;
                    return false;
                }
            }
            BindingEditTarget::Advanced(id) => {
                let Some(action) = game_actions::action(id) else {
                    self.error = "Unknown game action".into();
                    return false;
                };
                if binding
                    .as_ref()
                    .is_some_and(|b| match (source, action.axis.is_some(), b) {
                        (BindingSource::Keyboard, true, PhysicalBinding::DigitalAxis { .. }) => {
                            false
                        }
                        (BindingSource::Keyboard, false, PhysicalBinding::Key(_)) => false,
                        (BindingSource::Controller, true, PhysicalBinding::Axis { .. }) => false,
                        (
                            BindingSource::Controller,
                            false,
                            PhysicalBinding::Button(_)
                            | PhysicalBinding::Hat { .. }
                            | PhysicalBinding::Trigger(_)
                            | PhysicalBinding::AxisDirection { .. },
                        ) => false,
                        _ => true,
                    })
                {
                    self.error = "This physical input does not produce the selected action's digital or analog output".into();
                    return false;
                }
                let mut bindings = if append {
                    settings.action_assignment(id, source).0
                } else {
                    Vec::new()
                };
                if let Some(binding) = binding {
                    if !bindings.contains(&binding) {
                        bindings.push(binding);
                    }
                }
                if bindings.len() > 8 {
                    self.error = "An action supports at most eight physical bindings".into();
                    return false;
                }
                let Some(overrides) = settings.overrides_mut(source) else {
                    self.error = "Select a controller before editing controller assignments".into();
                    return false;
                };
                if let Some(row) = overrides.iter_mut().find(|a| &a.action == id) {
                    row.bindings = bindings;
                } else {
                    overrides.push(ActionBinding {
                        action: id.clone(),
                        bindings,
                    });
                }
            }
        }
        settings.binding_revision = settings.binding_revision.wrapping_add(1);
        self.require_release();
        true
    }
    pub(crate) fn resolve_conflict(&mut self, settings: &mut GameSettings, replace: bool) -> bool {
        let Some(conflict) = self.pending_conflict.take() else {
            return false;
        };
        self.require_release();
        if !replace {
            return false;
        }
        // Stage replacements on a clone so an invalid target never partially
        // deletes inherited or explicit assignments.
        let mut staged = settings.clone();
        for other in &conflict.conflicts {
            match other {
                BindingEditTarget::Simple(target) => {
                    if let Some(base) = staged.controls_base_mut() {
                        if let Err(error) = base.assign(*target, conflict.source, None) {
                            self.error = error;
                            return false;
                        }
                    }
                }
                BindingEditTarget::Advanced(id) => {
                    let remaining: Vec<_> = staged
                        .action_assignment(id, conflict.source)
                        .0
                        .into_iter()
                        .filter_map(|p| remove_physical_part(p, &conflict.binding))
                        .collect();
                    if let Some(overrides) = staged.overrides_mut(conflict.source) {
                        if let Some(row) = overrides.iter_mut().find(|a| &a.action == id) {
                            row.bindings = remaining;
                        } else {
                            overrides.push(ActionBinding {
                                action: id.clone(),
                                bindings: remaining,
                            });
                        }
                    }
                }
            }
        }
        if self.apply_assignment(
            &mut staged,
            &conflict.target,
            conflict.source,
            Some(conflict.binding),
            conflict.append,
        ) {
            *settings = staged;
            true
        } else {
            false
        }
    }
    pub(crate) fn clear(
        &mut self,
        settings: &mut GameSettings,
        target: BindingEditTarget,
        source: BindingSource,
    ) -> bool {
        self.assign(settings, target, source, None, false)
    }
    pub(crate) fn inherit(
        &mut self,
        settings: &mut GameSettings,
        action: &str,
        source: BindingSource,
    ) -> bool {
        let Some(overrides) = settings.overrides_mut(source) else {
            return false;
        };
        let before = overrides.len();
        overrides.retain(|a| a.action != action);
        if before == overrides.len() {
            return false;
        }
        settings.binding_revision = settings.binding_revision.wrapping_add(1);
        self.require_release();
        true
    }
    pub(crate) fn reset_group(&mut self, settings: &mut GameSettings, group: ActionGroup) {
        let mut staged = settings.clone();
        for source in [BindingSource::Controller, BindingSource::Keyboard] {
            if let Some(overrides) = staged.overrides_mut(source) {
                overrides
                    .retain(|a| !game_actions::action(&a.action).is_some_and(|a| a.group == group));
            }
            // The reset is explicitly confirmed by the presentation. Restore
            // inherited defaults and remove their conflicts from other active
            // groups through overrides, without changing the base layer.
            for default in inherited_actions(staged.controls_base(), source)
                .into_iter()
                .filter(|a| game_actions::action(&a.action).is_some_and(|a| a.group == group))
            {
                for physical in &default.bindings {
                    let conflicts = game_actions::conflicts(
                        &self.effective_actions(&staged, source),
                        &default.action,
                        physical,
                    );
                    for id in conflicts {
                        let remaining: Vec<_> = staged
                            .action_assignment(&id, source)
                            .0
                            .into_iter()
                            .filter_map(|p| remove_physical_part(p, physical))
                            .collect();
                        if let Some(overrides) = staged.overrides_mut(source) {
                            if let Some(row) = overrides.iter_mut().find(|a| a.action == id) {
                                row.bindings = remaining;
                            } else {
                                overrides.push(ActionBinding {
                                    action: id,
                                    bindings: remaining,
                                });
                            }
                        }
                    }
                }
            }
        }
        staged.binding_revision = staged.binding_revision.wrapping_add(1);
        *settings = staged;
        self.capture = None;
        self.pending_conflict = None;
        self.require_release();
    }
    pub(crate) fn reset_current_mode(
        &mut self,
        settings: &mut GameSettings,
        device: Option<&ControllerDeviceView>,
    ) {
        if settings.controls_mode() == ControlsMode::Simple {
            self.choose_base_preset(settings, device);
        } else {
            settings.reset_current_controls_mode();
        }
        self.capture = None;
        self.pending_conflict = None;
        self.require_release();
    }
    /// The full Restore Defaults command always returns to Simple PS2 controls,
    /// while the explicitly named Advanced/group resets remain narrower edits.
    pub(crate) fn restore_controls_defaults(
        &mut self,
        settings: &mut GameSettings,
        attached_devices: &[ControllerDeviceView],
    ) -> bool {
        let changed = settings.restore_controls_defaults(attached_devices);
        self.capture = None;
        self.pending_conflict = None;
        self.capture_baseline.clear();
        self.error.clear();
        self.require_release();
        changed
    }
    pub(crate) fn set_calibration(
        &mut self,
        settings: &mut GameSettings,
        stick: f32,
        trigger: f32,
        direction: f32,
    ) -> bool {
        if ![stick, trigger]
            .into_iter()
            .all(|v| v.is_finite() && (0.0..=0.95).contains(&v))
            || !direction.is_finite()
            || !(0.05..=0.95).contains(&direction)
        {
            self.error =
                "Stick/trigger deadzones must be 0-95%; stick direction threshold must be 5-95%"
                    .into();
            return false;
        }
        let Some(profile) = settings.selected_profile_mut() else {
            self.error = "Select a controller to calibrate".into();
            return false;
        };
        if (
            profile.stick_deadzone,
            profile.trigger_deadzone,
            profile.direction_threshold,
        ) == (stick, trigger, direction)
        {
            return false;
        }
        profile.stick_deadzone = stick;
        profile.trigger_deadzone = trigger;
        profile.direction_threshold = direction;
        settings.binding_revision = settings.binding_revision.wrapping_add(1);
        self.require_release();
        true
    }
    pub(crate) fn simple_rows(
        &self,
        settings: &GameSettings,
        device: Option<&ControllerDeviceView>,
    ) -> Vec<ControlsBindingRow> {
        Ps2Target::all()
            .into_iter()
            .map(|target| {
                let label = |source| {
                    settings
                        .controls_base()
                        .and_then(|base| base.binding(target, source))
                        .map(|p| p.label_for_device(device))
                        .unwrap_or_else(|| "Unassigned".into())
                };
                ControlsBindingRow {
                    target: BindingEditTarget::Simple(target),
                    label: target.label(),
                    controller: label(BindingSource::Controller),
                    keyboard: label(BindingSource::Keyboard),
                    controller_inherited: false,
                    keyboard_inherited: false,
                    controller_editable: settings.selected_device.is_some()
                        && !matches!(target, Ps2Target::AxisDirection { .. }),
                    keyboard_editable: !matches!(target, Ps2Target::Axis(_)),
                    controller_active: settings
                        .controls_base()
                        .and_then(|base| base.binding(target, BindingSource::Controller))
                        .is_some_and(|binding| self.binding_active(settings, &binding, device)),
                    keyboard_active: settings
                        .controls_base()
                        .and_then(|base| base.binding(target, BindingSource::Keyboard))
                        .is_some_and(|binding| self.binding_active(settings, &binding, None)),
                }
            })
            .collect()
    }
    pub(crate) fn advanced_rows(
        &self,
        settings: &GameSettings,
        group: ActionGroup,
        device: Option<&ControllerDeviceView>,
    ) -> Vec<ControlsBindingRow> {
        ACTIONS
            .iter()
            .filter(|a| a.group == group)
            .map(|action| {
                let (controller, controller_inherited) =
                    settings.action_assignment(action.id, BindingSource::Controller);
                let (keyboard, keyboard_inherited) =
                    settings.action_assignment(action.id, BindingSource::Keyboard);
                ControlsBindingRow {
                    target: BindingEditTarget::Advanced(action.id.into()),
                    label: action.label.into(),
                    controller: binding_list_label(&controller, device),
                    keyboard: binding_list_label(&keyboard, device),
                    controller_inherited,
                    keyboard_inherited,
                    controller_editable: settings.selected_device.is_some(),
                    keyboard_editable: true,
                    controller_active: controller
                        .iter()
                        .any(|binding| self.binding_active(settings, binding, device)),
                    keyboard_active: keyboard
                        .iter()
                        .any(|binding| self.binding_active(settings, binding, None)),
                }
            })
            .collect()
    }
    pub(crate) fn pressed_inputs(&self, device: &ControllerDeviceView) -> Vec<String> {
        let mut feedback = Vec::new();
        for index in &device.available_buttons {
            if device.buttons.get(*index).copied().unwrap_or(false) {
                feedback.push(PhysicalBinding::Button(*index).label_for_device(Some(device)));
            }
        }
        for index in &device.available_hats {
            if let Some(angle) = device.hats.get(*index).copied().flatten() {
                for direction in [0, 9000, 18000, 27000] {
                    let binding = PhysicalBinding::Hat {
                        index: *index,
                        direction,
                    };
                    if binding.value(&[], &[], &[], &device.hats, 0.15, 0.1) > 0.0 {
                        feedback.push(binding.label_for_device(Some(device)));
                    }
                }
                let _ = angle;
            }
        }
        for index in &device.available_axes {
            let Some(value) = device.axes.get(*index).copied().filter(|v| v.is_finite()) else {
                continue;
            };
            if device.kind.trigger_name(*index).is_some() {
                let pressure = (value.clamp(-1.0, 1.0) + 1.0) * 0.5;
                if pressure > 0.02 {
                    feedback.push(format!(
                        "{} - {:.0}%",
                        PhysicalBinding::Trigger(*index).label_for_device(Some(device)),
                        pressure * 100.0
                    ));
                }
            } else if value.abs() > 0.20 {
                feedback.push(
                    PhysicalBinding::AxisDirection {
                        index: *index,
                        positive: value > 0.0,
                    }
                    .label_for_device(Some(device)),
                );
            }
        }
        feedback
    }
    pub(crate) fn pressed_keyboard_inputs(&self) -> Vec<String> {
        self.observed_keys
            .iter()
            .map(|key| PhysicalBinding::Key(key.clone()).label())
            .collect()
    }
    fn binding_active(
        &self,
        settings: &GameSettings,
        binding: &PhysicalBinding,
        device: Option<&ControllerDeviceView>,
    ) -> bool {
        let (keys, buttons, axes, hats) = if matches!(
            binding,
            PhysicalBinding::Key(_) | PhysicalBinding::DigitalAxis { .. }
        ) {
            (self.observed_keys.as_slice(), &[][..], &[][..], &[][..])
        } else if let Some(device) = device.filter(|d| d.connected && d.binding_available(binding))
        {
            (
                &[][..],
                device.buttons.as_slice(),
                device.axes.as_slice(),
                device.hats.as_slice(),
            )
        } else {
            return false;
        };
        if let PhysicalBinding::Trigger(index) = binding {
            return axes.get(*index).is_some_and(|value| {
                value.is_finite() && (value.clamp(-1.0, 1.0) + 1.0) * 0.5 > 0.02
            });
        }
        let calibration = settings.selected_profile();
        game_actions::physical_value(
            binding,
            keys,
            buttons,
            axes,
            hats,
            calibration.map_or(0.15, |p| p.stick_deadzone),
            calibration.map_or(0.10, |p| p.trigger_deadzone),
            calibration.map_or(0.5, |p| p.direction_threshold),
        )
        .abs()
            > 0.0
    }
}
pub(super) fn profile_with_keyboard_preferences(
    settings: &GameSettings,
    device: &ControllerDeviceView,
) -> ControllerProfile {
    let mut profile = ControllerProfile::for_device(device);
    if let Some(base) = &mut profile.base_mapping {
        for row in &mut base.buttons {
            row.keyboard = settings
                .keyboard_base
                .as_ref()
                .and_then(|base| base.buttons.iter().find(|b| b.target == row.target))
                .and_then(|b| b.keyboard.clone());
        }
        for row in &mut base.axes {
            let keyboard = settings
                .keyboard_base
                .as_ref()
                .and_then(|base| base.axes.iter().find(|a| a.target == row.target));
            row.negative_key = keyboard.and_then(|a| a.negative_key.clone());
            row.positive_key = keyboard.and_then(|a| a.positive_key.clone());
        }
    }
    profile.keyboard_overrides = settings.keyboard_actions.clone();
    profile.mode = settings.keyboard_mode;
    profile
}
fn binding_list_label(
    bindings: &[PhysicalBinding],
    device: Option<&ControllerDeviceView>,
) -> String {
    if bindings.is_empty() {
        "Unassigned".into()
    } else {
        bindings
            .iter()
            .map(|p| p.label_for_device(device))
            .collect::<Vec<_>>()
            .join(", ")
    }
}
fn remove_physical_part(
    binding: PhysicalBinding,
    physical: &PhysicalBinding,
) -> Option<PhysicalBinding> {
    if let PhysicalBinding::DigitalAxis {
        mut negative,
        mut positive,
    } = binding
    {
        if negative
            .as_ref()
            .is_some_and(|k| PhysicalBinding::Key(k.clone()).overlaps(physical))
        {
            negative = None;
        }
        if positive
            .as_ref()
            .is_some_and(|k| PhysicalBinding::Key(k.clone()).overlaps(physical))
        {
            positive = None;
        }
        (negative.is_some() || positive.is_some())
            .then_some(PhysicalBinding::DigitalAxis { negative, positive })
    } else {
        (!binding.overlaps(physical)).then_some(binding)
    }
}
fn device_neutral(device: &ControllerDeviceView, baseline: &[f32]) -> bool {
    device
        .available_buttons
        .iter()
        .all(|i| !device.buttons.get(*i).copied().unwrap_or(false))
        && device
            .available_hats
            .iter()
            .all(|i| device.hats.get(*i).copied().flatten().is_none())
        && device.available_axes.iter().all(|i| {
            device.axes.get(*i).copied().is_none_or(|v| {
                !v.is_finite()
                    || if device.kind.trigger_name(*i).is_some() {
                        v < -0.80
                    } else if device.kind == DeviceKind::Generic {
                        // Unknown sliders may rest away from zero. Their quiet
                        // baseline is neither a guessed trigger nor stick center.
                        baseline
                            .get(*i)
                            .is_none_or(|rest| !rest.is_finite() || (v - rest).abs() < 0.20)
                    } else {
                        v.abs() < 0.20
                    }
            })
        })
}
fn capture_physical(
    device: &ControllerDeviceView,
    analog: bool,
    baseline: &[f32],
) -> Option<PhysicalBinding> {
    if !analog {
        if let Some(index) = device
            .available_buttons
            .iter()
            .find(|i| device.buttons.get(**i).copied().unwrap_or(false))
        {
            // Sony trigger buttons report a second digital signal. Capture the
            // corresponding analog trigger so its configured threshold remains
            // effective instead of accidentally bypassing it.
            let trigger = match (device.kind, *index) {
                (DeviceKind::DualShock4 | DeviceKind::DualSense, 6) => Some(3),
                (DeviceKind::DualShock4 | DeviceKind::DualSense, 7) => Some(4),
                _ => None,
            };
            if let Some(axis) = trigger.filter(|i| device.available_axes.contains(i)) {
                return Some(PhysicalBinding::Trigger(axis));
            }
            return Some(PhysicalBinding::Button(*index));
        }
        if let Some((index, angle)) = device
            .available_hats
            .iter()
            .find_map(|i| device.hats.get(*i).copied().flatten().map(|a| (*i, a)))
        {
            return Some(PhysicalBinding::Hat {
                index,
                direction: ((u32::from(angle) + 4500) / 9000 % 4 * 9000) as u16,
            });
        }
    }
    device.available_axes.iter().find_map(|index| {
        let value = device.axes.get(*index).copied().filter(|v| v.is_finite())?;
        if baseline
            .get(*index)
            .is_some_and(|rest| rest.is_finite() && (value - rest).abs() <= 0.40)
        {
            return None;
        }
        if device.kind.trigger_name(*index).is_some() {
            (!analog && (value + 1.0) * 0.5 > 0.55).then_some(PhysicalBinding::Trigger(*index))
        } else if value.abs() > 0.55 {
            Some(if analog {
                PhysicalBinding::Axis {
                    index: *index,
                    invert: false,
                }
            } else {
                PhysicalBinding::AxisDirection {
                    index: *index,
                    positive: value > 0.0,
                }
            })
        } else {
            None
        }
    })
}

pub(crate) fn physical_choices(
    device: &ControllerDeviceView,
    analog: bool,
) -> Vec<PhysicalBinding> {
    let mut choices = Vec::new();
    if !analog {
        choices.extend(
            device
                .available_buttons
                .iter()
                .map(|i| PhysicalBinding::Button(*i)),
        );
        choices.extend(device.available_hats.iter().flat_map(|index| {
            [0, 9000, 18000, 27000].map(|direction| PhysicalBinding::Hat {
                index: *index,
                direction,
            })
        }));
    }
    for index in &device.available_axes {
        if analog {
            choices.extend([false, true].map(|invert| PhysicalBinding::Axis {
                index: *index,
                invert,
            }));
        } else {
            choices.push(PhysicalBinding::Trigger(*index));
            choices.extend(
                [false, true].map(|positive| PhysicalBinding::AxisDirection {
                    index: *index,
                    positive,
                }),
            );
        }
    }
    choices
}
