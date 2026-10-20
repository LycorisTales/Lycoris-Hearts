//! Live CGame restart after combat. USA step1_01 TaskStart385580,
//! Step0 384ED0 and Step1 384B90; source preparation precedes Run.
use super::*;
use crate::message::window::Overlay;
use crate::{
    background::BackgroundLoad, combat::runtime::CharacterLoadOrder, interpreter::Interpreter,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct BattleFieldReturn {
    /// Step0 init/wait, Step1 hero/loading/start/event, then live event Step2.
    pub stage: u8,
    pub source_prepared: bool,
    pub event_route: bool,
}

impl BattleFieldReturn {
    pub fn fold_digest(&self, fold: &mut impl FnMut(u32)) {
        fold(u32::from(self.stage));
        fold(u32::from(self.source_prepared));
        fold(u32::from(self.event_route));
    }
}

impl World {
    pub(crate) fn battle_field_starting(&self) -> bool {
        self.battle
            .field_boot
            .is_some_and(|boot| boot.stage < 6 || self.application.flags_174 & 1 != 0)
    }

    pub(crate) fn battle_field_step0_finished(&self) -> bool {
        self.battle.field_boot.is_some_and(|boot| boot.stage >= 2)
    }

    pub(crate) fn prepare_battle_field_return(
        &mut self,
        assets: &mut dyn EventAssets,
    ) -> io::Result<()> {
        let Some(boot) = self.battle.field_boot.as_mut() else {
            return Ok(());
        };
        if boot.source_prepared {
            return Ok(());
        }
        assets.prepare_script_resource_metadata()?;
        if let Some(persons) = assets.person_schedule_assets()? {
            self.persons.assets = Some(persons);
        }
        if self.persons.assets.is_none() {
            return Err(io::Error::new(
                io::ErrorKind::NotFound,
                "field restart requires completed person schedule data",
            ));
        }
        // LoadCharaPutGroupData's completed source is the Step0 state1 gate.
        let groups = assets.chara_put_groups()?.ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::NotFound,
                "field restart requires completed CharaPutGroupData",
            )
        })?;
        self.chara_put_manager.prepare(Some(&groups))?;
        boot.source_prepared = true;
        Ok(())
    }

    pub(crate) fn battle_start_field_task(&mut self) -> io::Result<()> {
        if self.battle.field_boot.is_some() {
            return Ok(());
        }
        if !self.application.publish_started(2) {
            return Err(io::Error::other(
                "field restart has no admitted task2 source",
            ));
        }
        self.application.flags_176 &= !0x78;
        // TaskStart3855B4 zeroes the HeroProcess smoke accumulator.
        self.hero_speed_smoke_timer = 0.0;
        self.field_transition = None;
        self.event_leave = crate::event_leave::EventLeaveManager::default();
        self.retire_field_chara_put_manager();
        self.battle.field_boot = Some(BattleFieldReturn::default());
        Ok(())
    }

    /// TaskEnd removes the field managers while leaving person records alive.
    pub fn battle_retire_field_task(
        &mut self,
        assets: &mut dyn EventAssets,
        interpreter: &mut Interpreter,
    ) -> io::Result<()> {
        self.retire_field_chara_put_manager();
        self.exit_field_effect_resources();
        // USA385550 EnablePersonManager(false) follows CFieldEffectManager::Exit.
        self.release_person_character_slots(assets, interpreter)?;
        self.field_active = false;
        self.battle.field_boot = None;
        self.field_transition = None;
        self.event_leave = crate::event_leave::EventLeaveManager::default();
        self.messages
            .windows
            .set_overlay_running(Overlay::Field, false);
        self.talk_resources.release(1);
        self.talk_resources.release(2);
        Ok(())
    }

    pub(crate) fn run_battle_field_return(
        &mut self,
        assets: &mut dyn EventAssets,
        interpreter: &mut Interpreter,
    ) -> io::Result<()> {
        let Some(mut boot) = self.battle.field_boot else {
            return Ok(());
        };
        match boot.stage {
            0 => {
                if !boot.source_prepared {
                    return Ok(());
                }
                let dimensions = self.global_visual.native_dimensions().ok_or_else(|| {
                    io::Error::other(
                        "field restart has no source-qualified native display dimensions",
                    )
                })?;
                *self.camera_system.system.lens_mut() =
                    crate::camera_runtime::CameraLens::background_defaults(
                        dimensions.display[0] as i16,
                        dimensions.display[1] as i16,
                    );
                self.system_parameters =
                    system_parameters::SystemParameterState::from_app_flags_177(
                        self.system_parameters.app_flags_177() & !2,
                    );
                self.battle_window_message(0x1a, 1)?;
                let orders = self
                    .battle
                    .tables
                    .as_ref()
                    .ok_or_else(|| io::Error::other("field restart has no LoadAlwaysData table"))?
                    .permanent_character_orders
                    .clone();
                self.battle
                    .sources
                    .character_orders
                    .extend(orders.into_iter().map(|row| CharacterLoadOrder {
                        character: row[0],
                        model: row[1],
                        animation: row[2],
                        action: row[3],
                    }));
                self.initialize_field_effect_resources(assets)?;
                // Step0 3851A8 re-arms every scheduled person on each field start.
                self.initialize_person_records();
                self.rearm_person_schedules();
                self.field_active = true;
                boot.stage = 1;
            }
            1 => {
                // CharaPutGroupData is prepared separately from the outstanding
                // hero/always-data files, which Step1 waits on below.
                // USA384FE8 registers field class2 after its source load gate.
                self.chara_put_manager.register();
                let seed = self.session_seed.as_mut().ok_or_else(|| {
                    io::Error::other("field restart has no persistent configuration")
                })?;
                boot.event_route = seed.state.config.bytes()[2] & 1 != 0;
                seed.state.config.update_application_flag_byte(2, 1, 0)?;
                let (map, stand) = seed.state.config.field_map_and_stand();
                let position = seed.state.config.hero_position().map(f32::from_bits);
                let posture = seed.state.config.hero_posture().map(f32::from_bits);
                self.entry_context.set_map(map);
                self.entry_context.set_stand(u32::from(stand));
                self.entry_context.set_saved(Some(position), Some(posture));
                self.model_resources.set_fast(true);
                if !boot.event_route {
                    self.background_load_with_entry(
                        assets,
                        self.field_origin(),
                        BackgroundLoad {
                            slot: 1,
                            map: u32::from(map),
                            option: false,
                        },
                        0,
                    )?;
                    self.application.flags_174 |= 1;
                }
                self.policy.hero_loaded_at_entry = true;
                self.hero_loading(assets)?;
                // The scene's ReturnFieldStart observes this point next Run
                // and performs the native placement flag/game-mode tail.
                boot.stage = 2;
            }
            2 => {
                self.hero_loading(assets)?;
                let hero = u32::from(self.policy.current_character);
                if self
                    .actors
                    .iter()
                    .any(|actor| actor.number == hero && actor.data_attached)
                {
                    boot.stage = 3;
                }
            }
            3 => {
                // CheckLoading(0x3c): primitive texture, model, animation, BG.
                let model_idle = self.model_reads_idle.ok_or_else(|| {
                    io::Error::other("field restart has no completed model-read readiness")
                })?;
                let busy = !model_idle
                    || self
                        .model_resources
                        .models()
                        .iter()
                        .any(|node| node.file.status & 0xf != 0)
                    // IsAnmLoading2AB8E0 tests raw read bits 0..1, unlike
                    // IsModLoading. Completed animation status4 is ready;
                    // live actors' 0x3fc attachment bits still hold the gate.
                    || super::triggers::animations_loading(self)
                    || self
                        .actors
                        .iter()
                        .any(|actor| actor.model_load != crate::actors::ModelLoadState::Idle)
                    || self
                        .map
                        .slots
                        .slots()
                        .iter()
                        .any(|slot| slot.status & 3 != 0)
                    || self.battle.sources.textures.len()
                        != self.battle.sources.ready_textures.len();
                if !busy {
                    boot.stage = 4;
                }
            }
            4 => {
                self.battle.sources.loaded_parameter_kinds.remove(&3);
                self.battle.sources.loaded_parameter_kinds.remove(&5);
                self.battle.sources.loaded_parameter_kinds.remove(&6);
                self.model_resources.set_fast(false);
                self.application.flags_176 |= 0x78;
                self.messages
                    .windows
                    .set_overlay_running(Overlay::Field, true);
                let seed = self.session_seed.as_mut().ok_or_else(|| {
                    io::Error::other("field restart lost persistent configuration")
                })?;
                seed.state
                    .config
                    .update_application_flag_byte(3, 0x10, 0x10)?;
                self.map.world_clock.enabled = true;
                if let Some((file, _)) = seed.state.config.startup_script() {
                    self.script_files.seed(self.event_file);
                    self.script_files.request(i32::from(file));
                    self.event_file = self.script_files.file();
                    self.event_file_ready_tick = u64::MAX;
                    boot.stage = 5;
                } else {
                    seed.state.config.set_startup_script(0, 0);
                    self.begin_battle_return_step3();
                    self.battle.field_boot = None;
                    self.battle.field_return = None;
                    return Ok(());
                }
            }
            5 => {
                if self.script_files.pending() || self.tick < self.event_file_ready_tick {
                    return Ok(());
                }
                let (_, script) = self
                    .session_seed
                    .as_mut()
                    .ok_or_else(|| io::Error::other("field restart lost persistent configuration"))?
                    .state
                    .config
                    .take_startup_script()
                    .ok_or_else(|| {
                        io::Error::other("field event configuration disappeared before start")
                    })?;
                self.swap_background_data(1, true)?;
                let result = interpreter.set_script_number(
                    &mut WorldHost {
                        world: self,
                        assets,
                    },
                    1,
                    u32::from(script),
                    0,
                    0,
                    0.0,
                )?;
                if result.slot.is_some() {
                    self.application.flags_174 &= !1;
                    self.application.flags_176 |= 8;
                    // USA384E74 releases the generic scene camera hold only
                    // after SetScriptNumber accepted the authored event.
                    self.clock_environment.camera_halted = false;
                    self.field_transition = None;
                    // Step2 remains live: Command1C's map request must route
                    // back into Step3, even after the battle scene has ended.
                    boot.stage = 6;
                } else {
                    self.swap_background_data(1, false)?;
                    self.begin_battle_return_step3();
                    self.battle.field_boot = None;
                    self.battle.field_return = None;
                    return Ok(());
                }
                self.battle.field_return = None;
            }
            6 => {
                // USA384970..98C changes CGame Step2 to Step3 when Radi+174
                // bit0 is set. Script liveness is not the completion predicate.
                if self.application.flags_174 & 1 != 0 {
                    self.application.flags_176 &= !8;
                    self.begin_battle_return_step3();
                    self.battle.field_boot = None;
                    self.battle.field_return = None;
                    return Ok(());
                }
            }
            _ => return Err(io::Error::other("invalid native battle field-return stage")),
        }
        self.battle.field_boot = Some(boot);
        Ok(())
    }

    fn begin_battle_return_step3(&mut self) {
        self.field_transition = Some(field_transition_runtime::FieldTransition {
            state: 1,
            staged_map: self
                .map
                .slots
                .slots()
                .get(1)
                .filter(|slot| slot.status != 0)
                .map(|slot| u32::from(slot.map)),
            fade_seen_held: false,
            attach_data_held: false,
        });
    }
}

#[cfg(test)]
#[path = "../../tests/unit/world/battle_field_return.rs"]
mod tests;
