//! USA CRadiScene::GameModeChangeProc_Title and CRadiApp::ResetParameter.
//! Reset is a MainLoop tail operation, after the ordinary task watcher. The
//! loaded overlays are released before characters; title is registered only
//! after the last character has actually been deleted.
use super::*;
use crate::{game_state::ConfigState, interpreter::Interpreter};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TitleResetReceipt {
    pub reason: u32,
    pub requested_tick: u64,
    pub tick: u64,
    /// Radi+182 survives Scene.Initialize and ResetParameter. TitleTaskStart
    /// selects its native startup route from this value.
    pub game_mode_tag: u16,
    pub settings: [u8; 6],
    pub primitive_horizontal_scale_bits: u32,
}

impl TitleResetReceipt {
    /// CTitle::TaskStart 3843D0 routes on Radi+0x182: 5 and 6 go straight to
    /// MemoryCardLoadField (state 0x48), 0 to the power-on checks (0x11) and
    /// every other tag to EnixLogoInit (0x21). Field Step0 leaves 3 and a
    /// battle 4, so an event's or a game over's Reset1 both take the logo.
    /// This port's power-on also starts at the logo, so only the load-field
    /// route has no continuation here.
    pub fn continues_through_logo(&self) -> bool {
        self.reason == 1 && !matches!(self.game_mode_tag, 5 | 6)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ApplicationReset {
    pub reason: u32,
    pub requested_tick: u64,
    /// Radi+174 bits5..7: 1 release tasks, 2 delete characters, 3 initialize.
    pub stage: u8,
    /// CDB.SetDispMask(false,false), issued by Reset before any teardown.
    pub display_masked: bool,
    pub receipt: Option<TitleResetReceipt>,
    /// Host admission of the real title task/script after its logo phase.
    /// Retained with the World so seeks recover field/title lifetime correctly.
    pub title_started_tick: Option<u64>,
}

impl ApplicationReset {
    pub fn fold_digest(&self, fold: &mut impl FnMut(u32)) {
        fold(self.reason);
        fold(self.requested_tick as u32);
        fold((self.requested_tick >> 32) as u32);
        fold(u32::from(self.stage));
        fold(u32::from(self.display_masked));
        if let Some(receipt) = self.receipt {
            fold(1);
            fold(receipt.tick as u32);
            fold((receipt.tick >> 32) as u32);
            fold(u32::from(receipt.game_mode_tag));
            for byte in receipt.settings {
                fold(u32::from(byte));
            }
            fold(receipt.primitive_horizontal_scale_bits);
        } else {
            fold(0);
        }
        if let Some(tick) = self.title_started_tick {
            fold(1);
            fold(tick as u32);
            fold((tick >> 32) as u32);
        } else {
            fold(0);
        }
    }
}

/// ResetAllConfig2B47A0 preserves exactly config+0..1 and +4..7. Personal
/// records live in a different allocation and are not cleared by this call.
pub fn reset_all_config(config: &ConfigState) -> io::Result<(ConfigState, [u8; 6])> {
    let old = config.bytes();
    let settings = [old[0], old[1], old[4], old[5], old[6], old[7]];
    let mut bytes = vec![0; crate::game_state::CONFIG_BYTES];
    bytes[..2].copy_from_slice(&settings[..2]);
    bytes[4..8].copy_from_slice(&settings[2..]);
    let mut config = ConfigState::from_bytes(&bytes)?;
    config.set_current_character(1); // ResetParameter2B4CF8, after ResetAllConfig.
    Ok((config, settings))
}

impl World {
    pub(crate) fn apply_title_mode_request(&mut self, command: &DecodedCommand) -> bool {
        if command.opcode != 0x0a || command.argument & 0x3f != 5 {
            return false;
        }
        if !self.application.installed
            || !self.global_visual.source_qualified_persistence()
            || self.session_seed.is_none()
        {
            self.refuse_accuracy(
                "SC03",
                "native title reset requires the application and MainLoop owners",
            );
            return true;
        }
        let background = self.background_mode_low6();
        if background.is_none() {
            self.refuse_accuracy(
                "SC03",
                "native title reset requires the background lifecycle owner",
            );
            return true;
        }
        // ChangeGameMode2C2E50 refuses a pending scene, a busy background or
        // application transition; the caller still observes flag0=false.
        let accepted = self.game_mode.pending == 0
            && self.battle.scene_mode == 0
            && background == Some(0)
            && self.application.flags_174 & 0x0c == 0;
        self.field_transition_flags.push((0, accepted));
        if let Some(seed) = &mut self.session_seed {
            seed.state.set_config_event_flag(0, accepted);
        }
        if accepted {
            self.game_mode.pending = 5;
            self.game_mode.stage = 0;
            self.application.flags_174 &= !0x0c;
            self.application.flags_176 &= !0x20;
        }
        self.executed();
        true
    }

    pub fn native_title_reset(&self) -> Option<TitleResetReceipt> {
        self.application.reset.and_then(|reset| {
            reset
                .title_started_tick
                .is_none()
                .then_some(reset.receipt)
                .flatten()
        })
    }

    pub(crate) fn native_reset_active(&self) -> bool {
        self.application
            .reset
            .is_some_and(|reset| reset.receipt.is_none())
    }

    /// Scene task: the common stage0 prelude and TitleProc stage1 execute in
    /// the same Run. Reset itself only sets the application tail request.
    pub(crate) fn run_title_mode(&mut self) -> io::Result<()> {
        if self.game_mode.pending != 5 {
            return Ok(());
        }
        if self.game_mode.stage == 0 {
            self.map.world_clock.push_environment(1);
            self.map.animation.set_halt(8, 8);
            self.clock_environment.camera_halted = true;
            self.camera_system.system.set_suspended(true);
            self.clock_environment.scripts_halted = true;
            self.set_all_character_halts(8, 8);
            self.game_mode.stage = 1;
        }
        if self.game_mode.stage == 1 {
            self.fade
                .replace(0, ColorFade::new(0, 0x8000_0000, 0.0, 0x11, 0)?)?;
            if self.application.flags_174 & 0xe0 == 0 {
                self.application.flags_174 = (self.application.flags_174 & 0x1f) | 0x20;
                self.application.flags_176 &= !0x18;
                self.system_parameters =
                    system_parameters::SystemParameterState::from_app_flags_177(
                        self.system_parameters.app_flags_177() | 2,
                    );
                self.application.reset = Some(ApplicationReset {
                    reason: 1,
                    requested_tick: self.tick,
                    stage: 1,
                    display_masked: true,
                    receipt: None,
                    title_started_tick: None,
                });
            }
            self.game_mode.pending = 0;
            self.game_mode.stage = 0;
        }
        Ok(())
    }

    /// Native MainLoop tail2B5534. One switch arm runs per outer iteration;
    /// native task/deletion returns determine progress, never a countdown.
    pub(crate) fn run_application_reset(
        &mut self,
        assets: &mut dyn EventAssets,
        interpreter: &mut Interpreter,
    ) -> io::Result<Option<crate::bgm_control::BgmControlStep>> {
        let Some(mut reset) = self.application.reset else {
            return Ok(None);
        };
        if reset.receipt.is_some() {
            return Ok(None);
        }
        let mut sound_step = None;
        match reset.stage {
            1 => {
                let mut all_released = true;
                for index in 0..self.application.records.len() {
                    if self.application.release_process_task_slot(index) == -1 {
                        self.application.records[index] = application::ProcessTask::default();
                        self.application.artifacts[index] = None;
                    } else {
                        all_released = false;
                    }
                }
                if all_released {
                    self.game_speed = 1.0;
                    self.script_pause = Default::default();
                    self.application.reset_parameter_background_fallback();
                    self.global_visual
                        .reset_parameter(&mut self.application.flags_174)?;
                    self.pad.held = 0;
                    self.pad.edge = 0;
                    self.run_input = None;
                    self.in_game_pause = Default::default();
                    self.game_mode = Default::default();
                    self.movie.stop(
                        self.tick,
                        crate::movie::MovieStopReason::Script,
                        self.limits.movie_requests,
                    );
                    self.push_audio_request(AudioRequestKind::SeStop {
                        key: 0,
                        mask: 0,
                        fade: 0,
                    });
                    let mut native_bgm = self.audio.native_bgm.take();
                    if let Some(owner) = &mut native_bgm {
                        let order = u32::try_from(self.audio_requests.len())
                            .map_err(|_| io::Error::other("reset audio order overflow"))?;
                        let serial = self
                            .tick
                            .checked_mul(1u64 << 32)
                            .and_then(|tick| tick.checked_add(u64::from(order) + 1))
                            .ok_or_else(|| io::Error::other("reset BGM origin overflow"))?;
                        sound_step = Some(
                            owner
                                .reset(crate::bgm_control::BgmOrigin {
                                    session: 1,
                                    tick: self.tick,
                                    order,
                                    serial,
                                })
                                .map_err(|error| io::Error::other(error.to_string()))?,
                        );
                    }
                    let map_bank_serial = self.audio.map_bank_serial;
                    self.audio = AudioState {
                        native_bgm,
                        map_bank_serial,
                        ..Default::default()
                    };
                    self.end_battle_presentation_windows_with_scripts(assets, Some(interpreter))?;
                    self.messages = Default::default();
                    for slot in 0..4 {
                        self.talk_resources.release(slot);
                    }
                    self.talk_resources = Default::default();
                    self.talk = Default::default();
                    self.fade = FadeManager::empty();
                    self.fade_colors = [None; 3];
                    self.dissolve = None;
                    self.dissolve_frame = None;
                    self.vibration = Default::default();
                    self.vibration.initialize();
                    self.script_sprites = Default::default();
                    for index in 0..interpreter.slots().len() {
                        interpreter
                            .slot_mut(index)
                            .ok_or_else(|| {
                                io::Error::other("native reset script slot disappeared")
                            })?
                            .clear();
                    }
                    self.script_files = Default::default();
                    self.event_file = None;
                    self.pending_script_starts.clear();
                    // The native background is initialized, while this port's
                    // resource-incarnation serial must never alias an earlier
                    // admission in the same retained replay journal.
                    let next_load_serial = self.map.next_load_serial;
                    self.map = MapState {
                        next_load_serial,
                        ..Default::default()
                    };
                    self.map_particle_owner = None;
                    self.staged_particle_owners.clear();
                    self.map_wind = Default::default();
                    self.particle_observed_map = None;
                    // ResetAllConfig2B47A0 preserves config+0..1, including
                    // widescreen bit1. Display configuration survives scene teardown.
                    self.camera_system = SessionCamera {
                        display_option: self.camera_system.display_option,
                        ..SessionCamera::default()
                    };
                    self.camera = Default::default();
                    self.clock_environment = Default::default();
                    self.script_environment = Default::default();
                    self.field_active = false;
                    self.retire_field_chara_put_manager();
                    self.field_transition = None;
                    self.event_leave = Default::default();
                    reset.stage = 2;
                    self.application.flags_174 = (self.application.flags_174 & 0x1f) | 0x40;
                }
            }
            2 => {
                // DeleteAllCharacter(1)282600: descending physical slots,
                // cost starts2 and the loop includes cost==0. Clone deletion
                // consumes its genuine recursive cardinality.
                let mut index = self
                    .actors
                    .iter()
                    .map(|actor| i32::from(actor.id.index))
                    .max()
                    .unwrap_or(-1);
                let mut remaining = 2;
                while index >= 0 && remaining >= 0 {
                    if let Some(id) = self.actors.id_at_index(index as usize) {
                        let cost = self.actors.clone_deletion_order(id).len() as i32;
                        if self.battle.character(id).is_some() {
                            self.battle_delete_character(
                                assets,
                                Some(&mut *interpreter),
                                id,
                                false,
                            )?;
                        } else {
                            self.remove_actor_with_scripts(assets, Some(&mut *interpreter), id)?;
                        }
                        remaining -= cost;
                    }
                    index -= 1;
                }
                if index < 0 {
                    reset.stage = 3;
                    self.application.flags_174 = (self.application.flags_174 & 0x1f) | 0x60;
                }
            }
            3 => {
                let seed = self
                    .session_seed
                    .as_mut()
                    .ok_or_else(|| io::Error::other("reset lost persistent config"))?;
                let (config, settings) = reset_all_config(&seed.state.config)?;
                seed.state.config = config;
                seed.state.flags = seed.state.config.flags();
                seed.state.global_values = seed.state.config.global_values();
                seed.entry = Default::default();
                interpreter.flags = seed.state.flags.clone();
                interpreter.values.global = seed.state.global_values;
                self.policy.current_character = 1;
                self.map.world_clock = seed.state.config.world_clock();
                self.actors.reset_empty_manager()?;
                // ResetParameter2B4CA0 calls DataCenter.Initialize2AD3A0,
                // whose InitializeVaibrationData2AA660 releases file+58.
                self.vibration_sources.global_file_status = 0;
                self.character_files = Default::default();
                self.model_resources = Default::default();
                self.equipment_lists = Default::default();
                self.equipment_fades = Default::default();
                self.action_bindings.clear();
                self.object_registration.clear_for_native_reset();
                self.persons = Default::default();
                self.special_effects = None;
                self.battle = Default::default();
                self.battle_transition = Default::default();
                self.application.flags_174 = 0;
                self.application.flags_176 = 0;
                self.system_parameters.reset_parameter();
                self.application.pending_1ac = false;
                self.application.paf_slot3_requested = false;
                self.application.paf_slot3 = None;
                if self.application.set_process_task(reset.reason, 0).is_none() {
                    return Err(io::Error::other(
                        "native reset could not register title task1",
                    ));
                }
                reset.receipt = Some(TitleResetReceipt {
                    reason: reset.reason,
                    requested_tick: reset.requested_tick,
                    tick: self.tick,
                    game_mode_tag: self.application.game_mode_tag,
                    settings,
                    primitive_horizontal_scale_bits: if settings[0] & 2 != 0 {
                        0x3f3f_d9a1
                    } else {
                        1.0f32.to_bits()
                    },
                });
            }
            _ => return Err(io::Error::other("invalid native reset stage")),
        }
        self.application.reset = Some(reset);
        Ok(sound_step)
    }
}

#[cfg(test)]
#[path = "../../tests/unit/world/application_reset.rs"]
mod tests;
