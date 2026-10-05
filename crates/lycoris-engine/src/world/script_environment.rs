//! CRadiScript's retained Command11 SaveEnv, separate from time transitions.
use super::{
    World, camp_camera::CampCameraSnapshot, camp_window_status::CampWindowStatus, clock::Command11,
};
use crate::actors::ACTOR_SLOTS;
use std::io;

#[derive(Debug, Clone, Default, PartialEq)]
pub struct ScriptEnvironment {
    pub(crate) character_halts: Option<[u8; ACTOR_SLOTS]>,
    pub(crate) character_hidden: Option<[bool; ACTOR_SLOTS]>,
    pub(crate) map_visible: Option<Option<bool>>,
    pub(crate) camera: Option<CampCameraSnapshot>,
    pub(crate) windows: Option<CampWindowStatus>,
    pub(crate) camera_halt: Option<u8>,
    pub(crate) time_flag: Option<u8>,
    // Explicit residual until the ambient/light live owners are integrated.
    pub(crate) unresolved_mask: u32,
    pub(crate) ambient: Option<super::background_environment::AmbientSnapshot>,
    pub(crate) lights: Option<super::background_environment::LightSnapshot>,
}
impl ScriptEnvironment {
    pub fn retained_bytes(&self) -> usize {
        self.camera
            .as_ref()
            .map_or(0, CampCameraSnapshot::retained_bytes)
            + self
                .windows
                .as_ref()
                .map_or(0, CampWindowStatus::retained_bytes)
    }
    pub fn is_pristine(&self) -> bool {
        *self == Self::default()
    }
    pub fn fold_digest(&self, word: &mut impl FnMut(u32)) {
        word(u32::from(self.character_halts.is_some()));
        if let Some(saved) = self.character_halts {
            for value in saved {
                word(u32::from(value));
            }
        }
        word(u32::from(self.character_hidden.is_some()));
        if let Some(saved) = self.character_hidden {
            for value in saved {
                word(u32::from(value));
            }
        }
        word(
            self.map_visible
                .map_or(0, |v| 1 + v.map_or(0, |v| 1 + u32::from(v))),
        );
        word(u32::from(self.camera.is_some()));
        if let Some(saved) = &self.camera {
            saved.fold_digest(word);
        }
        word(u32::from(self.windows.is_some()));
        if let Some(saved) = &self.windows {
            saved.fold_digest(word);
        }
        word(self.camera_halt.map_or(0, |v| 1 + u32::from(v)));
        word(self.time_flag.map_or(0, |v| 1 + u32::from(v)));
        word(self.unresolved_mask);
        word(u32::from(self.ambient.is_some()));
        if let Some(saved) = self.ambient {
            saved.fold_digest(word);
        }
        word(u32::from(self.lights.is_some()));
        if let Some(saved) = self.lights {
            saved.fold_digest(word);
        }
    }
}

impl World {
    /// USA2CCCB0. Push order is ascending mask; Pop uses the reverse order.
    /// Saves are per subsystem and repeated pushes do not overwrite them.
    pub(super) fn script_environment_command(&mut self, command: Command11) -> io::Result<()> {
        let mask = command.mask;
        let control = command.control;
        if command.pop {
            if mask & 0x100 != 0
                && let Some(saved) = self.script_environment.windows.take()
            {
                saved.restore(self)?;
            }
            if mask & 0x80 != 0
                && let Some(saved) = self.script_environment.camera.take()
            {
                saved.pop(&mut self.camera_system);
            }
            if mask & 0x40 != 0
                && let Some(saved) = self.script_environment.map_visible.take()
            {
                self.map.visibility.restore_display(0, saved);
            }
            if mask & 0x20 != 0
                && let Some(saved) = self.script_environment.character_hidden.take()
            {
                for (index, hidden) in saved.into_iter().enumerate() {
                    if let Some(id) = self.actors.id_at_index(index)
                        && let Some(actor) = self.actors.get_mut(id)
                    {
                        actor.render.no_render = hidden;
                    }
                }
            }
            if mask & 0x10 != 0
                && let Some(saved) = self.script_environment.character_halts.take()
            {
                for (index, halt) in saved.into_iter().enumerate() {
                    if let Some(id) = self.actors.id_at_index(index)
                        && let Some(actor) = self.actors.get_mut(id)
                    {
                        actor.halt_mask = halt;
                    }
                }
            }
            if mask & 8 != 0
                && let Some(saved) = self.script_environment.lights.take()
            {
                saved.restore(&mut self.map.environment.lights);
            }
            if mask & 4 != 0
                && let Some(saved) = self.script_environment.ambient.take()
            {
                self.map.environment.restore_ambient(saved);
                let clear = saved.clear_14b0 & 0x00ff_ffff;
                self.map.environment_colour = Some(clear);
                self.camera_system.system.set_environment_colour(clear);
            }
            if mask & 2 != 0 {
                if let Some(saved) = self.script_environment.camera_halt.take() {
                    self.camera_system.system.set_halt(saved, 0xff);
                }
                if let Some(saved) = self.map.animation_halt_saved.take() {
                    self.map.animation.set_halt(saved, 0xff);
                }
            }
            if mask & 1 != 0 {
                self.map.world_clock.pop_environment();
                if let Some(saved) = self.script_environment.time_flag.take() {
                    self.system_parameters.store_11(u32::from(saved));
                }
            }
            self.script_environment.unresolved_mask &= !mask;
        } else {
            if mask & 1 != 0 {
                if self.map.world_clock.saved.is_none() {
                    self.script_environment.time_flag =
                        Some(self.system_parameters.read_11() as u8);
                }
                self.map.world_clock.push_environment(control & 3);
            }
            if mask & 2 != 0 {
                let mode = (control >> 4) & 3;
                if mode != 0 && self.map.animation_halt_saved.is_none() {
                    self.map.animation_halt_saved = Some(self.map.animation.halt_byte());
                    self.map.animation.set_halt(((mode - 1) << 4) as u8, 0x10);
                }
                let mode = (control >> 2) & 3;
                if mode != 0 && self.script_environment.camera_halt.is_none() {
                    self.script_environment.camera_halt =
                        Some(self.camera_system.system.halt_byte());
                    self.camera_system
                        .system
                        .set_halt(((mode - 1) << 4) as u8, 0x10);
                }
            }
            if mask & 4 != 0
                && self.script_environment.ambient.is_none()
                && self.script_environment.unresolved_mask & 4 == 0
            {
                if self.map.environment.ambient_quad_qualified {
                    self.script_environment.ambient =
                        Some(super::background_environment::AmbientSnapshot {
                            raw_1460: self.map.environment.raw_1460,
                            clear_14b0: self.map.environment_colour.unwrap_or(0),
                        });
                } else {
                    self.script_environment.unresolved_mask |= 4;
                }
            }
            if mask & 8 != 0
                && self.script_environment.lights.is_none()
                && self.script_environment.unresolved_mask & 8 == 0
            {
                if self.map.environment.light_qualified {
                    self.script_environment.lights = Some(
                        self.map
                            .environment
                            .lights
                            .push((control >> 6) & 3, (control >> 8) & 3),
                    );
                } else {
                    self.script_environment.unresolved_mask |= 8;
                }
            }
            if mask & 0x10 != 0 && self.script_environment.character_halts.is_none() {
                self.script_environment.character_halts = Some(std::array::from_fn(|index| {
                    self.actors
                        .id_at_index(index)
                        .and_then(|id| self.actors.get(id))
                        .map_or(0, |actor| actor.halt_mask)
                }));
                let bits = ((control >> 10) & 0xff) as u8;
                let selected = ((control >> 18) & 0xff) as u8;
                for actor in self.actors.iter_mut() {
                    actor.halt_mask = (actor.halt_mask & !selected) | (bits & selected);
                }
            }
            if mask & 0x20 != 0 && self.script_environment.character_hidden.is_none() {
                self.script_environment.character_hidden = Some(std::array::from_fn(|index| {
                    self.actors
                        .id_at_index(index)
                        .and_then(|id| self.actors.get(id))
                        .is_some_and(|actor| !actor.data_attached || actor.render.no_render)
                }));
                let mode = (control >> 26) & 3;
                if mode != 0 {
                    for actor in self.actors.iter_mut() {
                        actor.render.no_render = (mode - 1) & 1 != 0;
                    }
                }
            }
            if mask & 0x40 != 0 && self.script_environment.map_visible.is_none() {
                self.script_environment.map_visible = Some(self.map.visibility.display(0));
                let mode = (control >> 28) & 3;
                if mode != 0 {
                    self.map.visibility.set_display(0, (mode - 1) & 1 == 0);
                }
            }
            if mask & 0x80 != 0 && self.script_environment.camera.is_none() {
                self.script_environment.camera =
                    Some(CampCameraSnapshot::push(&mut self.camera_system)?);
            }
            if mask & 0x100 != 0 && self.script_environment.windows.is_none() {
                let mode = (control >> 30) & 3;
                let saved = match mode {
                    1 => Some(CampWindowStatus::push_with_flags(self, false, true)?),
                    2 => Some(CampWindowStatus::push_with_flags(self, true, false)?),
                    _ => None,
                };
                self.script_environment.windows = saved;
            }
        }
        if self.script_environment.unresolved_mask & mask & 0x0c != 0 {
            self.note_once("session.clock.save_environment_partial",
                "Command11 retains source-qualified static ambient and optional glare/flare state. This map has animated or unavailable ambient/light quad sources; existing Picture sampling continues and these SaveEnv fields remain unresolved.".to_owned(), Some(0x11));
        }
        if self.map.environment.lights.enabled() {
            self.note_once("session.background.light_gf_renderer_unowned",
                "Native glare/flare controller state is retained, but its enabled GPU effect is not implemented.".to_owned(), Some(0x11));
        }
        self.executed();
        Ok(())
    }
}

#[cfg(test)]
#[path = "../../tests/unit/world/script_environment.rs"]
mod tests;
