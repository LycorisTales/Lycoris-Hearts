use super::World;
use crate::normal_save::SaveGame;
use std::io;

impl World {
    /// Build an ordinary save from the running field. The caller must stop the
    /// worker at a completed Run boundary, after sync_session_seed publishes
    /// the interpreter flags/values and world clock.
    pub fn capture_normal_save(&self) -> io::Result<SaveGame> {
        if self
            .game_mode
            .menu
            .items_use
            .as_ref()
            .is_some_and(|child| child.has_hp_lease())
        {
            return Err(io::Error::new(
                io::ErrorKind::WouldBlock,
                "normal save cannot flatten an outstanding Camp recovery transaction",
            ));
        }
        if !self.field_active || self.map.transition.is_some() {
            return Err(io::Error::new(
                io::ErrorKind::WouldBlock,
                "normal save requires a settled field",
            ));
        }
        if self.application.task_readiness(2) != 4 {
            return Err(io::Error::new(
                io::ErrorKind::WouldBlock,
                "normal save requires ready field task 2",
            ));
        }
        let map = self.map.displayed.ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::WouldBlock,
                "normal save has no displayed field map",
            )
        })?;
        let map = u16::try_from(map)
            .ok()
            .filter(|map| *map <= 0x03ff)
            .ok_or_else(|| {
                io::Error::new(
                    io::ErrorKind::InvalidData,
                    "normal save map exceeds packed field range",
                )
            })?;
        let seed = self.session_seed.as_ref().ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::InvalidInput,
                "normal save has no persistent game state",
            )
        })?;
        if seed.state.config.flags() != seed.state.flags
            || seed.state.config.global_values() != seed.state.global_values
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "normal save was requested before script state publication",
            ));
        }
        let playtime = self
            .playtime
            .ok_or_else(|| {
                io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "normal save has no ps task playtime",
                )
            })?
            .seconds();
        let character = u32::from(seed.state.config.current_character());
        let hero = self
            .actors
            .find(character, 0)
            .and_then(|id| self.actors.get(id))
            .ok_or_else(|| {
                io::Error::new(
                    io::ErrorKind::WouldBlock,
                    "normal save has no live hero actor",
                )
            })?;
        let mut state = seed.state.clone();
        self.restore_form_name_for_save(&mut state);
        state.normalize_normal_save();
        // A save from the camp (mod feature `camp-save`) records the field the
        // camp returns to. The camp stopped the clock and selected counter 0
        // (SaveAndHalt), and RestoreField puts back the clock it kept; the
        // hero pose is the one the camp stored at entry in the config, which
        // the camp exit applies again after an armour change and which `state`
        // already holds.
        let camp_save = self.camp_save_in_progress();
        let mut clock = self.map.world_clock;
        if camp_save && let Some(environment) = self.game_mode.environment.as_ref() {
            clock.counters = environment.clock.counters;
            clock.selected = environment.clock.selected;
            clock.running = environment.clock.running;
            clock.enabled = environment.clock.enabled;
        }
        state.config.set_world_clock(clock);
        // The config's map-and-stand word names the current field map and
        // entry stand. Host saving resumes the live hero pose through stand
        // zero, which reads the saved hero position and posture on field entry
        // rather than a stale entrance stand.
        state.config.set_field_map_and_stand(map, 0);
        // The music now playing, which a load of this save brings back.
        state.config.set_saved_bgm(
            self.native_save_bgm_state(),
            self.audio.bgm[2].staged_music.unwrap_or(0) as u16,
        );

        if !camp_save {
            let position = hero.local_position();
            state
                .config
                .set_hero_position([position.x, position.y, position.z, 1.0]);

            let posture = hero.rotate.target_euler_for_save();
            state
                .config
                .set_hero_posture([posture[0], posture[1], posture[2], 0.0]);
        }
        Ok(SaveGame {
            native_header_crc: None,
            build: self.build,
            playtime,
            state,
        })
    }

    pub fn prepare_normal_save(&mut self) -> io::Result<SaveGame> {
        self.cancel_camp_item_use_for_owner_change("normal save preparation")?;
        let saved = self.capture_normal_save()?;
        let config = &saved.state.config;
        let (map, stand) = config.field_map_and_stand();
        let position = config.hero_position().map(f32::from_bits);
        let posture = config.hero_posture().map(f32::from_bits);
        // EntryContext is the runtime mirror of the config's map-and-stand word
        // and hero pose. Keep it coherent with the config writes before the
        // next script Run.
        let seed = self.session_seed.as_mut().expect("capture checked seed");

        seed.state.config.set_field_map_and_stand(map, stand);
        seed.state.config.set_hero_position(position);
        seed.state.config.set_hero_posture(posture);
        self.entry_context.set_map(map);
        self.entry_context.set_stand(u32::from(stand));
        self.entry_context.set_saved(Some(position), Some(posture));
        Ok(saved)
    }
}
