//! Settled field-map bootstrap for the explicitly temporary debug entry.
use super::{EventAssets, World, map_change};
use crate::{background::BackgroundLoad, commands::request::RequestOrigin, fade::ColorFade};
use lycoris_core::GameBuild;
use std::io;

impl World {
    pub fn enter_native_field(&mut self, assets: &mut dyn EventAssets) -> io::Result<()> {
        if !matches!(self.build, GameBuild::Usa | GameBuild::Japan) {
            return Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "Invalid game source",
            ));
        }
        self.persons.assets = assets.person_schedule_assets()?;
        self.prepare_field_chara_put_manager(assets)?;
        let seed = self.session_seed.as_ref().ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::InvalidInput,
                "native field entry requires initialized persistent seed",
            )
        })?;
        let map = seed.entry.active_map.ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::InvalidInput,
                "native field entry seed has no active map",
            )
        })?;
        if map > 0x3ff {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "field map exceeds packed entry range",
            ));
        }
        let position = seed.entry.hero_position;
        let rotation = seed.entry.hero_posture;
        let saved_stand = u32::from(seed.state.config.field_map_and_stand().1);
        let ordinary_boot = matches!(
            seed.provenance.source,
            crate::game_state::SeedSource::NewGame
                | crate::game_state::SeedSource::Imported
                | crate::game_state::SeedSource::NormalSave
        );
        // Field boot hydrates saved person records. Schedule selection belongs
        // to the person build at the authored time-change boundary. Every
        // field start re-arms the scheduled persons, not only the first.
        self.initialize_person_records();
        self.rearm_person_schedules();
        self.policy.hero_loaded_at_entry = true;
        // The field start ends with game mode tag 3; a later game mode 5 hands
        // that tag to the title's logo route.
        self.application.game_mode_tag = 3;
        // The field start clears the stick-as-d-pad byte: on the field the left
        // stick sets no direction bit in the pad words.
        *self.stick_as_dpad_mut() = 0;

        self.load_always_data(assets)?;
        self.initialize_field_effect_resources(assets)?;
        self.request_field_hero(assets)?;
        self.settle_entry_shared_models(assets)?;
        self.finish_field_hero(assets)?;
        self.entry_context.set_map(u16::try_from(map).map_err(|_| {
            io::Error::new(
                io::ErrorKind::InvalidInput,
                "field map exceeds packed entry range",
            )
        })?);
        // The saved location word: low ten bits map, high six bits stand.
        self.entry_context.set_stand(saved_stand);
        self.entry_context.set_saved(
            Some(position.map(f32::from_bits)),
            Some(rotation.map(f32::from_bits)),
        );
        self.background_load_with_entry(
            assets,
            RequestOrigin {
                tick: 0,
                slot: 0,
                mode: 3,
                script: 0,
            },
            BackgroundLoad {
                slot: 0,
                map,
                option: false,
            },
            0,
        )?;
        self.prepare_map_entry(assets, map)?;

        map_change::resume_field_initializer(self, map);
        let _ = map_change::setting_map_with_init_suppressed(self, assets, 7, true)?;
        self.reset_native_field_placement(assets)?;
        self.chara_put_manager.register();
        self.field_active = true;
        self.hero_speed_smoke_timer = 0.0;
        // The field task start also zeroes the step-5 state and the lockout
        // timers.
        self.application.field_game.task_start();
        self.resume_field_step3_after_attachment();
        self.battle_transition.native_reset_parameter_ready = ordinary_boot;
        self.map.visibility.set_display(0, true);

        self.fade.replace(
            0,
            ColorFade::new(
                0,
                map_change::CHANGE_FADE_END,
                0.0,
                map_change::CHANGE_FADE_FLAGS,
                0,
            )?,
        )?;
        Ok(())
    }

    /// Field entry while a config event is pending. First-game route 1 has no
    /// map yet: event 500/1 must select it. A Continue seed can already name
    /// its restored map, in which case the field start attaches that scene
    /// before the event begins.
    pub fn enter_native_script_field(&mut self, assets: &mut dyn EventAssets) -> io::Result<()> {
        if !matches!(self.build, GameBuild::Usa | GameBuild::Japan) {
            return Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "Invalid game source",
            ));
        }
        let seed = self.session_seed.as_ref().ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::InvalidInput,
                "native script field entry requires initialized persistent seed",
            )
        })?;
        let ordinary_boot = matches!(
            seed.provenance.source,
            crate::game_state::SeedSource::NewGame
                | crate::game_state::SeedSource::Imported
                | crate::game_state::SeedSource::NormalSave
        );
        if seed.entry.active_map.is_some() {
            return self.enter_native_field(assets);
        }
        self.persons.assets = assets.person_schedule_assets()?;
        self.prepare_field_chara_put_manager(assets)?;
        self.initialize_person_records();
        self.rearm_person_schedules();
        self.policy.hero_loaded_at_entry = true;
        // The field start's game mode tag 3.
        self.application.game_mode_tag = 3;
        // The field start clears the stick-as-d-pad byte.
        *self.stick_as_dpad_mut() = 0;
        self.load_always_data(assets)?;
        self.initialize_field_effect_resources(assets)?;
        self.request_field_hero(assets)?;
        self.settle_entry_shared_models(assets)?;
        self.finish_field_hero(assets)?;
        self.chara_put_manager.register();
        self.field_active = true;
        self.hero_speed_smoke_timer = 0.0;
        // The field task start also zeroes the step-5 state and the lockout
        // timers.
        self.application.field_game.task_start();
        self.battle_transition.native_reset_parameter_ready = ordinary_boot;
        Ok(())
    }

    /// Every field start, title Continue included, loads the always-resident
    /// character rows. Besides the water ripple's model 2/animation 1402 the
    /// rows pin 4014 model 1, whose P_smoke01 the ground effect emits for the
    /// Feather Earring trail. The battle field restart queues the same rows
    /// (battle_field_return).
    fn load_always_data(&mut self, assets: &mut dyn EventAssets) -> io::Result<()> {
        self.initialize_ground_water_resources(assets)?;
        // The resident table comes with the combat source.
        if !assets.character_file_source_owned() {
            return Ok(());
        }
        let Some(tables) = assets.prepare_battle_tables()? else {
            return Ok(());
        };
        for row in &tables.permanent_character_orders {
            self.admit_character_order(
                assets,
                crate::combat::runtime::CharacterLoadOrder {
                    character: row[0],
                    model: row[1],
                    animation: row[2],
                    action: row[3],
                },
            )?;
        }
        Ok(())
    }

    pub(crate) fn reset_native_field_placement(
        &mut self,
        assets: &mut dyn EventAssets,
    ) -> io::Result<()> {
        let hero = self
            .actors
            .iter()
            .find(|actor| actor.number == u32::from(self.policy.current_character))
            .map(|actor| actor.id);
        if let Some(id) = hero {
            if let Some(hero) = self.actors.get_mut(id) {
                // Placement clears no-render.
                hero.render.no_render = false;
            }

            if let Some(hero) = self.actors.get_mut(id) {
                hero.animation.field_lasting = None;
            }
            self.animation.park_direct(
                &mut self.actors,
                id,
                crate::complement::AnimationRequest {
                    index: 1,
                    slot: 0,
                    behaviour: crate::complement::behaviour::REPLACE,
                    end_frame: 1.0,
                    ..crate::complement::AnimationRequest::default()
                },
            );

            self.ez_animation_unbilled(
                assets,
                id,
                crate::complement::EzRequest {
                    request: 1,
                    flags: 6,
                    pending_blend: Some(0.0),
                    play_speed: 1.0,
                },
            )?;

            if let Some(hero) = self.actors.get_mut(id)
                && let Some(mut idle) = hero.animation.field_lasting
            {
                idle.resolution.motion = 1;
                idle.resolution.group = 0;
                idle.resolution.index = 1;
                idle.pending_blend = Some(0.0);
                crate::animation_request_scheduler::admit_immediate(
                    &mut hero.animation.field_immediate,
                    10,
                    idle,
                );
            }

            self.animation.move_end_differ_bits(&mut self.actors, id);
            if let Some(hero) = self.actors.get_mut(id) {
                hero.anim.set_root_delta([0.0; 3]);
                hero.animation.root_delta = [0.0; 3];
                hero.animation.root_delta_world_space = false;
                hero.animation.root_delta_native_frame = false;
                super::fall_control::clear_actor_fall(hero);
            }
        }
        // Resets capture, life 1 + forever bit 7, and disables all
        // position/posture axes. A negative coefficient encodes exactly that
        // existing CameraSystem state; +1 would omit forever bit 7.
        self.camera_system.system.arm_capture(-1.0);
        Ok(())
    }
}

#[cfg(test)]
#[path = "../../tests/unit/world/field_entry/tests.rs"]
mod tests;
