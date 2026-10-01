//! Track synthetic menu-key lifetimes independently of current binding gates.

#[derive(Default)]
pub(super) struct KeyboardNavigation {
    held: Vec<(String, Vec<egui::Key>)>,
}

impl KeyboardNavigation {
    /// `resolved` permits a new press. Releases always use the keys emitted by
    /// the original press, including after capture, modal, or profile changes.
    pub(super) fn update(
        &mut self,
        events: &mut Vec<egui::Event>,
        physical: &str,
        pressed: bool,
        repeat: bool,
        resolved: Option<u16>,
    ) {
        let existing = self.held.iter().position(|(source, _)| source == physical);
        if !pressed {
            if let Some(index) = existing {
                let (_, keys) = self.held.swap_remove(index);
                for key in keys {
                    if !self.held.iter().any(|(_, held)| held.contains(&key)) {
                        events.push(key_event(key, false, false));
                    }
                }
            }
            return;
        }
        let Some(mask) = resolved else {
            return;
        };
        if let Some(index) = existing {
            // A repeat must not adopt a new profile's assignment while the
            // original physical key is still held.
            if repeat {
                events.extend(
                    self.held[index]
                        .1
                        .iter()
                        .map(|key| key_event(*key, true, true)),
                );
            }
            return;
        }
        if repeat {
            // A key held through menu opening/capture is not a new press.
            return;
        }
        let keys: Vec<_> = [
            (16, egui::Key::ArrowUp, "ArrowUp"),
            (64, egui::Key::ArrowDown, "ArrowDown"),
            (128, egui::Key::ArrowLeft, "ArrowLeft"),
            (32, egui::Key::ArrowRight, "ArrowRight"),
            (16384, egui::Key::Enter, "Enter"),
            (8192, egui::Key::Escape, "Escape"),
            (1024, egui::Key::PageUp, "PageUp"),
            (2048, egui::Key::PageDown, "PageDown"),
        ]
        .into_iter()
        .filter_map(|(bit, key, native)| (mask & bit != 0 && physical != native).then_some(key))
        .collect();
        for key in &keys {
            if !self.held.iter().any(|(_, held)| held.contains(key)) {
                events.push(key_event(*key, true, false));
            }
        }
        if !keys.is_empty() {
            self.held.push((physical.to_owned(), keys));
        }
    }

    pub(super) fn clear(&mut self, events: &mut Vec<egui::Event>) {
        let mut keys = Vec::new();
        for (_, held) in self.held.drain(..) {
            for key in held {
                if !keys.contains(&key) {
                    keys.push(key);
                }
            }
        }
        events.extend(keys.into_iter().map(|key| key_event(key, false, false)));
    }
}

fn key_event(key: egui::Key, pressed: bool, repeat: bool) -> egui::Event {
    egui::Event::Key {
        key,
        physical_key: None,
        pressed,
        repeat,
        modifiers: Default::default(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::game_actions::{ActionBinding, PhysicalBinding};
    use crate::game_settings::{
        BindingEditTarget, BindingSource, ControllerProfile, ControlsEditor, ControlsMode,
        GameSettings, Ps2Button, Ps2Target,
    };
    use lycoris_engine::pad::InputContext;

    fn deliver(ctx: &egui::Context, events: &mut Vec<egui::Event>) {
        let mut output = ctx.run_ui(
            egui::RawInput {
                events: std::mem::take(events),
                ..Default::default()
            },
            |_| {},
        );
        output.textures_delta.clear();
    }

    #[test]
    fn mapped_confirm_releases_during_capture_and_raw_escape_still_recovers() {
        let mut settings = GameSettings::default();
        let mut navigation = KeyboardNavigation::default();
        let mut events = Vec::new();
        let ctx = egui::Context::default();
        let mut controls = ControlsEditor::new();
        let mask = settings
            .resolve_keyboard(InputContext::Menus, &["KeyZ".into()])
            .held;
        navigation.update(&mut events, "KeyZ", true, false, Some(mask));
        deliver(&ctx, &mut events);
        assert!(ctx.input(|input| input.key_down(egui::Key::Enter)));

        controls.begin_capture(
            BindingEditTarget::Simple(Ps2Target::Button(Ps2Button::Cross)),
            BindingSource::Keyboard,
            false,
        );
        assert!(controls.blocks_close());
        navigation.update(&mut events, "KeyZ", false, false, None);
        deliver(&ctx, &mut events);
        assert!(!ctx.input(|input| input.key_down(egui::Key::Enter)));
        controls.observe_keys(&[]);
        controls.poll_capture(&mut settings, &[]);
        assert!(controls.capturing());
        assert!(!controls.waiting_for_release());

        // Physical Escape is delivered by winit, regardless of synthetic gates.
        navigation.update(&mut events, "Escape", true, false, None);
        events.push(key_event(egui::Key::Escape, true, false));
        assert!(!controls.capture_keyboard(&mut settings, "Escape".into()));
        deliver(&ctx, &mut events);
        assert!(ctx.input(|input| input.key_pressed(egui::Key::Escape)));
        assert!(!controls.capturing());
    }

    #[test]
    fn held_key_releases_its_original_assignment_after_mode_and_profile_change() {
        let mut settings = GameSettings::default();
        let mut navigation = KeyboardNavigation::default();
        let mut events = Vec::new();
        let ctx = egui::Context::default();
        let mask = settings
            .resolve_keyboard(InputContext::Menus, &["KeyZ".into()])
            .held;
        navigation.update(&mut events, "KeyZ", true, false, Some(mask));
        deliver(&ctx, &mut events);
        assert!(ctx.input(|input| input.key_down(egui::Key::Enter)));

        settings.keyboard_mode = ControlsMode::Advanced;
        settings.keyboard_actions = vec![ActionBinding {
            action: "menu_confirm".into(),
            bindings: vec![PhysicalBinding::Key("KeyV".into())],
        }];
        assert_eq!(
            settings
                .resolve_keyboard(InputContext::Menus, &["KeyZ".into()])
                .held,
            0
        );
        let mut profile = ControllerProfile::built_in("second".into(), true, false);
        profile.mode = ControlsMode::Advanced;
        profile.keyboard_overrides = vec![
            ActionBinding {
                action: "menu_confirm".into(),
                bindings: vec![PhysicalBinding::Key("KeyV".into())],
            },
            ActionBinding {
                action: "menu_cancel".into(),
                bindings: vec![PhysicalBinding::Key("KeyZ".into())],
            },
        ];
        settings.selected_device = Some(profile.device_id.clone());
        settings.profiles.push(profile);
        let mask = settings
            .resolve_keyboard(InputContext::Menus, &["KeyZ".into()])
            .held;
        assert_eq!(mask, 8192);
        navigation.update(&mut events, "KeyZ", true, true, None);
        assert!(events.is_empty());
        navigation.update(&mut events, "KeyZ", false, false, Some(mask));
        deliver(&ctx, &mut events);
        assert!(!ctx.input(|input| input.key_down(egui::Key::Enter)));
        assert!(!ctx.input(|input| input.key_down(egui::Key::Escape)));

        navigation.update(&mut events, "KeyZ", true, false, Some(mask));
        deliver(&ctx, &mut events);
        assert!(ctx.input(|input| input.key_down(egui::Key::Escape)));
    }

    #[test]
    fn shared_confirm_sources_release_only_after_the_last_key_and_focus_clear() {
        let mut navigation = KeyboardNavigation::default();
        let mut events = Vec::new();
        let ctx = egui::Context::default();
        navigation.update(&mut events, "KeyZ", true, false, Some(16384));
        navigation.update(&mut events, "KeyV", true, false, Some(16384));
        deliver(&ctx, &mut events);
        navigation.update(&mut events, "KeyZ", false, false, None);
        deliver(&ctx, &mut events);
        assert!(ctx.input(|input| input.key_down(egui::Key::Enter)));
        navigation.update(&mut events, "KeyV", false, false, None);
        deliver(&ctx, &mut events);
        assert!(!ctx.input(|input| input.key_down(egui::Key::Enter)));

        navigation.update(&mut events, "KeyZ", true, false, Some(16384));
        deliver(&ctx, &mut events);
        navigation.clear(&mut events);
        deliver(&ctx, &mut events);
        assert!(!ctx.input(|input| input.key_down(egui::Key::Enter)));
        navigation.update(&mut events, "KeyZ", true, true, Some(16384));
        assert!(events.is_empty());
    }
}
