//! CRadiScene/BattleMain effects applied to the existing World owners.
use super::*;
use crate::{
    combat::{
        finish::{CountdownValue, FieldClassEvidence, FinishEffect, HeroActionEvidence},
        runtime::*,
    },
    interpreter::Interpreter,
};

/// Native stand stores truncate to a signed word (`cvt.w.s`, which saturates
/// rather than refusing), then retain its low16 bits. The field saver does
/// not clamp positions to the signed-halfword range. GameModeChangeProc_Battle
/// 2C3B28..2C3B88: atan2f(look.x, look.z), look.y in place of a zero z, then
/// `mul.s` 4096, `div.s` 0x40C90FDA, `cvt.w.s`.
fn saved_field_stand(position: [f32; 3], look: [f32; 3]) -> io::Result<[i16; 4]> {
    use crate::fall_control::ee;
    let halfword = |value: f32| -> io::Result<i16> { Ok(ee::cvt_w_s(value) as i16) };
    let yaw = super::fall_ground::atan2f(
        look[0],
        if ee::eq(0.0, look[2]) {
            look[1]
        } else {
            look[2]
        },
    );
    Ok([
        halfword(position[0])?,
        halfword(position[1])?,
        halfword(position[2])?,
        halfword(ee::div(ee::mul(4096.0, yaw), f32::from_bits(0x40c9_0fda)))?,
    ])
}

pub(super) struct BattleHost<'a> {
    pub world: &'a mut World,
    pub assets: &'a mut dyn EventAssets,
    pub interpreter: &'a mut Interpreter,
    pub sync: f32,
}

#[cfg(test)]
#[path = "../../tests/unit/world/battle_lifecycle.rs"]
mod tests;

impl World {
    pub(crate) fn battle_start_camp(
        &mut self,
        assets: &mut dyn EventAssets,
        interpreter: &mut Interpreter,
    ) -> io::Result<bool> {
        let Some(mut runtime) = self.battle.runtime.clone() else {
            return Ok(false);
        };
        let sync = self.battle.presentation.sync();
        let accepted = runtime
            .start_camp_host(&mut BattleHost {
                world: self,
                assets,
                interpreter,
                sync,
            })?
            .is_some();
        self.battle.observed_phase = Some(runtime.phase());
        self.battle.runtime = Some(runtime);
        Ok(accepted)
    }

    pub(crate) fn battle_start_volty(
        &mut self,
        assets: &mut dyn EventAssets,
        interpreter: &mut Interpreter,
        actor: ActorId,
    ) -> io::Result<bool> {
        let Some(character) = self.battle.character(actor) else {
            return Ok(false);
        };
        let user = BattleId::from(character.order);
        let Some(mut runtime) = self.battle.runtime.clone() else {
            return Ok(false);
        };
        let sync = self.battle.presentation.sync();
        let accepted = runtime
            .set_volty_break_host(
                user,
                &mut BattleHost {
                    world: self,
                    assets,
                    interpreter,
                    sync,
                },
            )?
            .is_some();
        self.battle.runtime = Some(runtime);
        Ok(accepted)
    }

    fn battle_push_environment(&mut self, kind: SaveEnvironment) -> io::Result<()> {
        let actor_halts = std::array::from_fn(|index| {
            self.actors
                .id_at_index(index)
                .and_then(|id| self.actors.get(id))
                .map_or(0, |actor| actor.halt_mask)
        });
        match kind {
            SaveEnvironment::Scene => {
                if self.battle.scene_environment.is_some() {
                    return Ok(());
                }
                let seed = self.session_seed.as_mut().ok_or_else(|| {
                    io::Error::other("scene environment push requires persistent configuration")
                })?;
                let clock = &self.map.world_clock;
                self.battle.scene_environment = Some(game_mode::CampEnvironment {
                    clock: clock::ClockEnvironment {
                        counters: clock.counters,
                        selected: clock.selected,
                        running: clock.running,
                        enabled: clock.enabled,
                    },
                    map_halt: self.map.animation.halt_byte(),
                    actor_halts,
                    display: None,
                    windows: None,
                    camera: None,
                    camera_halted: self.clock_environment.camera_halted,
                    scripts_halted: self.clock_environment.scripts_halted,
                    audio_pushed: false,
                });
                self.battle.scene_environment_colour = self.map.environment_colour;
                self.battle.scene_time_flag = self.system_parameters.app_flags_177() & 0x20;
                // PushRadiTimeEnable(1) clears cfg+3 bit4; it does not select
                // another clock or discard its fractional/native counters.
                seed.state.config.update_application_flag_byte(3, 0x10, 0)?;
                self.map.world_clock.enabled = false;
                self.map.animation.set_halt(8, 8);
                self.clock_environment.camera_halted = true;
            }
            SaveEnvironment::BattleCharacters => {
                if self.battle.character_halts.is_some() {
                    return Ok(());
                }
                self.battle.character_halts = Some(actor_halts);
            }
        }
        self.set_all_character_halts(8, 8);
        Ok(())
    }

    fn battle_pop_environment(&mut self, kind: SaveEnvironment) {
        let halts = match kind {
            SaveEnvironment::Scene => {
                // USA2C41C0..424C and 2C44AC..451C pass true to every Pop.
                // That argument discards the saved allocation: PopRadiTime,
                // Ambient, CharacterHalt, CameraHalt and MapAnimation skip
                // their restoring stores when a1 != 0. The newly installed
                // map and field task own the live values at this point.
                self.battle.scene_environment = None;
                self.battle.scene_environment_colour = None;
                self.battle.scene_time_flag = 0;
                return;
            }
            SaveEnvironment::BattleCharacters => {
                let Some(halts) = self.battle.character_halts.take() else {
                    return;
                };
                halts
            }
        };
        self.restore_character_halts(halts, 0xff);
    }

    fn battle_save_field_state(&mut self) -> io::Result<()> {
        let seed = self
            .session_seed
            .as_mut()
            .ok_or_else(|| io::Error::other("battle field save requires persistent state"))?;
        let mut saved_position = [0.0; 4];
        let mut saved_posture = [0.0; 4];
        if let Some(hero) = self
            .actors
            .find(u32::from(seed.state.config.current_character()), 0)
            .and_then(|id| self.actors.get(id))
        {
            if hero.data_attached {
                let position = hero.local_position();
                saved_position = [position.x, position.y, position.z, 1.0];
            }
            let posture = hero.rotate.target_euler_for_save();
            saved_posture = [posture[0], posture[1], posture[2], 0.0];
        }
        // USA2C3938 clears both vectors if the controlled class is absent;
        // absence must not retain the position of an earlier field entry.
        seed.state.config.set_hero_position(saved_position);
        seed.state.config.set_hero_posture(saved_posture);
        let map = self.map.data_map().unwrap_or(0) as u16;
        seed.state.config.set_field_map_and_stand(map, 0);
        // USA2C3990..3B88: physical character slots, instance word exactly0,
        // and a nonzero persistent schedule-list halfword qualify the stand.
        for actor in self
            .actors
            .iter()
            .filter(|actor| actor.number < 0x131 && actor.packed == 0)
        {
            let Some(person) = seed.state.people.get_mut(actor.number) else {
                continue;
            };
            if u16::from_le_bytes([person.prefix()[0x70], person.prefix()[0x71]]) == 0 {
                continue;
            }
            let (position, look) = if actor.data_attached {
                let local = actor.local_posture();
                let [x, y, z, w] =
                    crate::dynamics::root_quaternion([local.pitch, local.yaw, local.roll]);
                // CQuaternion::GetLookAtVector1E9720, preserving the native
                // multiply/add order rather than decomposing a world yaw.
                (
                    actor.placement.position.as_array(),
                    [
                        2.0 * (x * z - w * y),
                        2.0 * (y * z + w * x),
                        1.0 - 2.0 * (x * x + y * y),
                    ],
                )
            } else {
                ([0.0; 3], [0.0, 0.0, 1.0])
            };
            let stand = saved_field_stand(position, look)?;
            for (index, value) in stand.into_iter().enumerate() {
                person.prefix_mut()[0x68 + index * 2..0x6a + index * 2]
                    .copy_from_slice(&value.to_le_bytes());
            }
        }
        Ok(())
    }

    fn battle_initialize_character_algorithms(&mut self) {
        // InitializeCharaAlgorithmData2AB1A0 walks every node, adds it to the
        // deletion owner, then clears DataCenter+40 regardless of refcounts.
        let files = self
            .character_files
            .nodes()
            .iter()
            .filter(|(key, _)| key.kind == crate::character_files::ALGORITHM_KIND)
            .map(|(key, node)| (*key, node.incarnation))
            .collect::<Vec<_>>();
        for (key, incarnation) in files {
            self.character_files
                .release_amount(key, incarnation, u32::MAX);
        }
        self.battle.algorithms.clear();
        self.battle.algorithm_digests.clear();
    }

    fn battle_background_camera_byte(&mut self, offset: u16, value: u8) -> io::Result<()> {
        match offset {
            // USA PushCameraHalt2C1F88..1FAC and LoadMapWait3D2B5C
            // address the same BG+1514->byte1. Keep its session scheduling
            // alias in sync so clearing the scene hold resumes camera Run.
            1 => {
                self.camera_system.system.set_suspended(value != 0);
                self.clock_environment.camera_halted = value != 0;
            }
            _ => {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    format!("unqualified battle background camera byte {offset:#x}"),
                ));
            }
        }
        self.battle.background_camera_bytes.insert(offset, value);
        Ok(())
    }

    fn battle_background_flags(&mut self, clear: u16, set: u16) {
        self.battle.background_flags = (self.battle.background_flags & !clear) | set;
        // BackGround+1502 bit1 bypasses map-object collision hiding at
        // USA271430..4468. Reuse its live owner rather than a battle mirror.
        if clear & 2 != 0 {
            self.map.object_display.force_visible = false;
        }
        if set & 2 != 0 {
            self.map.object_display.force_visible = true;
        }
    }

    fn battle_clear_background_camera_flags(&mut self) {
        self.camera_system.system.clear_battle_filter_flags();
        self.battle.background_camera_bytes.clear();
    }

    pub(super) fn battle_delete_background_cameras(&mut self) {
        self.camera_system.system.clear_scene_process_state();
        self.camera_system.reset_scene_objects();
        self.camera_system.bound_lens = None;
        self.camera_system.pending_cut = None;
    }

    fn battle_delete_managers(
        &mut self,
        assets: &mut dyn EventAssets,
        interpreter: &mut Interpreter,
    ) -> io::Result<()> {
        // TaskEnd3D3120 invokes the conversation destructor, whose first call
        // is DeleteAllRequest3BE7B4. Its script/portrait cleanup must run while
        // the shared interpreter and prepared scene sources still exist.
        self.battle_clear_banter(assets, Some(&mut *interpreter))?;
        self.battle.conversation = Default::default();
        // AttackParamManager384B70 releases the tactics sets, item array and
        // dummy sets. Acquisition3836E0 drops its result/learning arrays.
        self.battle.progression.tactics_attacks.clear();
        self.battle.progression.item_attacks.clear();
        self.battle.progression.reward_participants.clear();
        self.battle.acquisition = Default::default();
        // Both native cursor destructors387700 delete a surviving owned field
        // class. Usually DeleteAllCharacter already removed it; retain the
        // source lookup so partial allocation/teardown paths also retire it.
        if let Some(cursors) = self.battle.presentation.cursors.take() {
            for cursor in cursors {
                if cursor.number != 0
                    && let Some(id) = self.actors.find(cursor.number, 0)
                {
                    self.remove_actor_with_scripts(assets, Some(&mut *interpreter), id)?;
                }
            }
        }
        self.battle.managers_present = false;
        Ok(())
    }

    pub(super) fn battle_stop_windows_for_task_with_scripts(
        &mut self,
        assets: &mut dyn EventAssets,
        mut interpreter: Option<&mut Interpreter>,
        task: u32,
    ) -> io::Result<()> {
        // StopWindowProcessByTaskNumber301380 sends message2 before unlinking
        // and destroying each matching process. Resident and field windows
        // survive; the class table carries the same native task numbers.
        for class in crate::message::window::CLASSES
            .iter()
            .filter(|class| u32::from(class.overlay.argument()) == task)
        {
            let number = class.id as u16;
            let dedicated = self.battle.presentation.windows.contains_key(&number)
                || (number == 3 && self.battle.presentation.results.is_some())
                || (number == 4 && self.battle.presentation.analysis.is_some())
                || (number == 0x0f && self.battle.presentation.countdown.is_some())
                || (number == 0x15 && self.battle.presentation.tactics.is_some());
            if dedicated {
                self.battle_window_message_with_scripts(
                    assets,
                    interpreter.as_deref_mut(),
                    number,
                    2,
                )?;
            }
            if self.messages.windows.get(class.id).is_some() {
                self.window_send(class.id, 2, None);
            }
        }
        if task == 4 {
            // The process destructor releases these allocations immediately,
            // unlike an ordinary requested frame-out which can animate.
            self.battle.presentation.hud = None;
            self.battle.presentation.retiring_huds.clear();
            self.battle.presentation.volty_damage = None;
            self.battle.presentation.retiring_volty_damage.clear();
            self.messages
                .windows
                .set_overlay_running(crate::message::window::Overlay::Battle, false);
        }
        if task == 5 {
            self.messages
                .windows
                .set_overlay_running(crate::message::window::Overlay::BattleEnd, false);
        }
        self.window_list_changed();
        Ok(())
    }

    pub(crate) fn run_battle_scene(
        &mut self,
        assets: &mut dyn EventAssets,
        interpreter: &mut Interpreter,
        sync: f32,
    ) -> io::Result<()> {
        self.run_battle_owner(assets, interpreter, sync, false)
    }
    pub(crate) fn run_battle_main(
        &mut self,
        assets: &mut dyn EventAssets,
        interpreter: &mut Interpreter,
        sync: f32,
    ) -> io::Result<()> {
        self.run_battle_owner(assets, interpreter, sync, true)
    }
    fn run_battle_owner(
        &mut self,
        assets: &mut dyn EventAssets,
        interpreter: &mut Interpreter,
        sync: f32,
        main: bool,
    ) -> io::Result<()> {
        if let Some(reason) = &self.battle.failed {
            return Err(io::Error::other(reason.clone()));
        }
        let Some(mut runtime) = self.battle.runtime.clone() else {
            return Ok(());
        };
        if main
            && runtime.phase() == BattlePhase::BattleLoop
            && runtime
                .finish()
                .is_some_and(|finish| finish.needs_hero_investigator())
            && let Some(hero) = self
                .battle
                .characters
                .iter_mut()
                .find(|character| character.controlled_hero)
        {
            hero.investigator_mut();
        }
        let mut host = BattleHost {
            world: self,
            assets,
            interpreter,
            sync,
        };
        let result = if main {
            runtime.run_main_host(sync, &mut host)
        } else {
            runtime.run_scene_host(&mut host)
        };
        match result {
            Ok(_) => {
                self.battle.elapsed = runtime.elapsed();
                self.battle.result_word = runtime.result_word();
                self.battle.observed_phase = Some(runtime.phase());
                if runtime.finished()
                    && let Some(request) = self.battle_transition.last_request.as_mut()
                {
                    request.result =
                        battle_transition::BattleTransitionResult::Completed(runtime.result_word());
                }
                self.battle.runtime = Some(runtime);
                Ok(())
            }
            Err(error) => {
                // Effects earlier in this native call may have run scripts. Like
                // the actor manager, a failed call cannot be retried as a new Run.
                self.battle.failed = Some(error.to_string());
                Err(error)
            }
        }
    }

    /// The application watcher survives scene pause and finishes native task
    /// retirement before starting a newly admitted task4.
    pub(crate) fn run_battle_task_watcher(
        &mut self,
        assets: &mut dyn EventAssets,
        interpreter: &mut Interpreter,
    ) -> io::Result<()> {
        let Some(mut runtime) = self.battle.runtime.clone() else {
            // Camp belongs to the ordinary application watcher. A field-only
            // session has no BattleRuntime, but still finishes TaskEnd9. That
            // includes the field itself when a field event's GameMode 5 has
            // Reset release every task (USA2B51A8, CGame::TaskEnd 385550).
            // Only task4's TaskEnd needs the battle runtime.
            for index in 0..self.application.records.len() {
                let row = self.application.records[index];
                if row.number != 4 && row.status == 9 {
                    self.battle_stop_windows_for_task_with_scripts(
                        assets,
                        Some(interpreter),
                        row.number,
                    )?;
                    if row.number == 2 {
                        self.battle_retire_field_task(assets, interpreter)?;
                    } else if row.number == 3 {
                        self.retire_camp_application_task()?;
                    } else if row.number == 1 {
                        // CTitle::TaskEnd 3842D0 returns 0 in the same call.
                        // IsOverlayRunning 302150 is ProcessTaskReady()==4.
                        self.messages
                            .windows
                            .set_overlay_running(crate::message::window::Overlay::Title, false);
                    }
                    self.application.records[index].status = 8;
                    self.application.records[index].task_present = false;
                    self.application.records[index].task_ready_byte = 0;
                }
                // GameModeChangeProc_Field 2C4550's RunProcessTask(2,0) on a
                // field row SetProcessTask could reload (none was live) lets
                // the watcher start CGame (TaskStart 385580) once its overlay
                // group is free. Step0 384ED0 routes on Radi+182 in
                // run_battle_field_return: new game, load, battle return or
                // the repeating state1.
                if row.number == 2
                    && (3..=6).contains(&row.status)
                    && row.flags & 3 == 0
                    && self.battle_admit_task_group(assets, Some(interpreter), 2)?
                {
                    self.battle_start_field_task()?;
                }
            }
            return Ok(());
        };
        // Like USA2B4DA0, each row is observed when its physical turn arrives.
        // A group admission may issue a later row's release in this same Run.
        for index in 0..self.application.records.len() {
            let row = self.application.records[index];
            if row.number == 5
                && matches!(row.status, 5 | 6)
                && self.application.artifacts[index].is_some()
                && self.battle_admit_task_group(assets, Some(interpreter), 5)?
            {
                // The loaded step2_01 header has no task constructor. The
                // ordinary watcher keeps a held overlay at status6, then
                // reaches status7 with a null task when hold bit1 is released.
                // ProcessTask::readiness maps that native null task to four.
                let task = &mut self.application.records[index];
                task.status = if row.flags & 2 != 0 { 6 } else { 7 };
                task.task_present = false;
                task.task_ready_byte = 0;
            }
            if row.status == 9 {
                // USA2B51A8: a removed task finishes TaskEnd before the
                // retained overlay changes to status8/readiness6.
                self.battle_stop_windows_for_task_with_scripts(
                    assets,
                    Some(interpreter),
                    row.number,
                )?;
                if row.number == 4 {
                    let mut host = BattleHost {
                        world: self,
                        assets,
                        interpreter,
                        sync: 0.0,
                    };
                    if !runtime.task_end_host(&mut host)?.complete {
                        continue;
                    }
                }
                if row.number == 2 {
                    self.battle_retire_field_task(assets, interpreter)?;
                }
                if row.number == 3 {
                    self.retire_camp_application_task()?;
                }
                self.application.records[index].status = 8;
                self.application.records[index].task_present = false;
                self.application.records[index].task_ready_byte = 0;
            }
            // The source watcher table372880 routes raw8 to its no-op tail.
            // Its file remains owned until group eviction or ResetParameter.
            if row.number == 4
                && (3..=6).contains(&row.status)
                && row.flags & 3 == 0
                && runtime.phase() == BattlePhase::TaskStart
                && self.battle_admit_task_group(assets, Some(interpreter), 4)?
            {
                let mut host = BattleHost {
                    world: self,
                    assets,
                    interpreter,
                    sync: 0.0,
                };
                runtime.task_start_host(&mut host)?;
            }
            if row.number == 2
                && (3..=6).contains(&row.status)
                && row.flags & 3 == 0
                && self.battle_admit_task_group(assets, Some(interpreter), 2)?
            {
                self.battle_start_field_task()?;
            }
        }
        self.battle.runtime = Some(runtime);
        Ok(())
    }

    /// USA2B4EB8 releases every other physical row in the new overlay's
    /// source-qualified group. Only release==-1 permits destruction/file
    /// release; issuing a release or waiting for TaskEnd holds admission.
    fn battle_admit_task_group(
        &mut self,
        assets: &mut dyn EventAssets,
        mut interpreter: Option<&mut Interpreter>,
        number: u32,
    ) -> io::Result<bool> {
        let group = application::ApplicationTasks::process_task_group(number)
            .ok_or_else(|| io::Error::other("native process task group is unavailable"))?;
        let mut complete = true;
        for index in 0..self.application.records.len() {
            let row = self.application.records[index];
            if row.status == 0
                || row.number == number
                || application::ApplicationTasks::process_task_group(row.number) != Some(group)
            {
                continue;
            }
            if row.status == 7 {
                self.battle_stop_windows_for_task_with_scripts(
                    assets,
                    interpreter.as_deref_mut(),
                    row.number,
                )?;
            }
            let released = self.application.release_process_task_slot(index);
            if released == -1 {
                // TaskEnd has completed. This is the native file/destructor
                // boundary, not merely a readiness publication.
                self.application.records[index] = application::ProcessTask::default();
                self.application.artifacts[index] = None;
            } else {
                complete = false;
            }
        }
        Ok(complete)
    }
}

/// USA3CF39C..3CF3B0 searches the requesting number/instance, mode2 and
/// attack event number together. Another actor's script15 cannot keep this
/// Volty's outer character-halt save alive after its own event has retired.
fn volty_script_live(interpreter: &Interpreter, pending: Option<&PendingVolty>) -> bool {
    pending.is_some_and(|pending| {
        pending.script.is_some_and(|script| {
            crate::interpreter::search_script_slot(
                interpreter.slots(),
                crate::interpreter::SlotQuery {
                    character: pending.user.number as u16,
                    variant: pending.user.instance as u16,
                    mode: Some(2),
                    script: Some(script as u32),
                },
                -1,
            )
            .is_some()
        })
    })
}

impl BattleLifecycleHost for BattleHost<'_> {
    fn observe(&self, _phase: BattlePhase) -> io::Result<BattleEvidence> {
        let world = &self.world;
        let seed = world
            .session_seed
            .as_ref()
            .ok_or_else(|| io::Error::other("battle lifecycle requires persistent party state"))?;
        let identity = |actor| {
            world
                .battle
                .character(actor)
                .map(|character| BattleId::from(character.order))
        };
        let characters = world
            .battle
            .characters
            .iter()
            .map(|character| {
                let plugin = world.battle.plugins.get(&character.actor);
                LifecycleCharacter {
                    id: BattleId::from(character.order),
                    team: character.team,
                    role: if character.leader {
                        1
                    } else {
                        character.order.flags.role()
                    },
                    effect: character.effect,
                    hero: character.controlled_hero,
                    attached: plugin.is_some_and(|plugin| plugin.attached),
                    order_not_attached: character.order.flags.not_attached(),
                    attach_status: character.attach_status,
                    live: character.live(),
                    controlled: character.order.character
                        == u32::from(seed.state.config.current_character())
                        && character.order.instance as u8 == 0,
                    ailment: character.ailment,
                    ailment_cured_by_event: crate::combat::effects::ailment_permissions(
                        character.ailment,
                    )
                    .is_ok_and(|p| p.cure_by_event),
                    cure_on_finish_effect: character.has_effect(0x76),
                    rebirth_wait: character.action.revive_state != 0,
                    has_comthink_control: plugin.is_some_and(|plugin| plugin.ids[0] == 0x102),
                    action_can_volty: character.action.can_volty_break(),
                    volty_percent: character.volty.percent(),
                    ailment_can_attack: crate::combat::action::ailment_can_attack(
                        character.ailment,
                    ),
                    formation_member: character.action.formation_member,
                    target: character.target.and_then(identity),
                    volty_script: plugin
                        .and_then(|plugin| plugin.catalog.attacks.get(&12))
                        .map(|attack| i32::from(attack.script)),
                    save_volty_revision: character.revisions.save_volty,
                }
            })
            .collect::<Vec<_>>();
        let packing_busy = world.packing_files.pending().next().is_some();
        let background_loading = world
            .map
            .slots
            .slots()
            .iter()
            .any(|slot| slot.status & 3 != 0);
        let model_loading = world
            .model_resources
            .models()
            .iter()
            .any(|node| node.file.status & 0xf != 0)
            || world
                .actors
                .iter()
                .any(|actor| actor.model_load != crate::actors::ModelLoadState::Idle);
        let animations_loading = super::triggers::animations_loading(world);
        let mut trigger_busy = 0u32;
        if world.talk_resources.is_loading(-1) {
            trigger_busy |= 2;
        }
        if model_loading {
            trigger_busy |= 8;
        }
        if animations_loading {
            trigger_busy |= 0x10;
        }
        if background_loading {
            trigger_busy |= 0x20;
        }
        if world.action_files_loading() {
            trigger_busy |= 0x80;
        }
        let sound_busy = world.battle_sound_loading()?;
        if sound_busy {
            trigger_busy |= 0x40;
        }
        if world.script_files.pending() || world.tick < world.event_file_ready_tick {
            trigger_busy |= 0x100;
        }
        if !world.battle.sources.ready {
            trigger_busy |= 5;
        }
        if packing_busy || trigger_busy != 0 || world.character_files.pending().next().is_some() {
            trigger_busy |= 0x8000;
        }
        let field_classes = world
            .actors
            .iter()
            .filter(|actor| actor.packed & 255 == 0)
            .map(|actor| FieldClassEvidence {
                class_id: actor.number,
                battle_character: world
                    .battle
                    .characters
                    .iter()
                    .position(|character| character.actor == actor.id),
            })
            .collect();
        let hero_action = world
            .battle
            .characters
            .iter()
            .find(|character| character.controlled_hero)
            .map(|character| HeroActionEvidence {
                investigator: character.investigator.map(|i| i.finish),
                action_status: character.action.public_status(),
            });
        let flag = |id| self.interpreter.flags.get(id);
        Ok(BattleEvidence {
            paused: world.in_game_pause.holds_simulation(),
            tactics_window_doing: world.battle_tactics_window_doing(),
            formation_pause_running: world.battle_formation_pause_running(),
            entry: Some(EntryEvidence {
                // USA3D2BE8 reads Background+04, the primary slot's map ID.
                // DeleteData clears it even while the last displayed scene
                // is retained. Reading that scene here skips reloading an
                // arena when an event starts another battle on the same map.
                current_map: world.map.slots.slots()[0].map,
                fallback_map: world.application.battle_fallback_map,
                secondary_map: world
                    .map
                    .slots
                    .slots()
                    .get(2)
                    .filter(|slot| slot.status != 0)
                    .map(|slot| slot.map),
                field_running: world.application.task_readiness(2) == 4,
                field_return_map: seed.state.config.field_map_and_stand().0,
                talk_window_status: self.interpreter.values.global[18] as i32,
                task4_readiness: world.application.task_readiness(4),
                battle_fade_at_hold: world.battle.presentation.battle_fade_at_hold(),
                packing_busy,
            }),
            loading: Some(LoadingEvidence {
                packing_busy,
                script_file_busy: world.script_files.pending()
                    || world.tick < world.event_file_ready_tick,
                background_loading,
                background_busy: world.map.transition.is_some(),
                // USA3D2764..277C asks SearchScriptSlot(0,0,3,0,-1):
                // only initializer0 holds this wait, not every map script.
                type3_script_live: self
                    .interpreter
                    .script_running(map_change::MAP_SCRIPT_MODE, map_change::MAP_SCRIPT_NUMBER),
                sound_busy,
                trigger_busy,
                technique_loaded: world.battle.sources.technique_requested
                    && world.battle.tables.is_some(),
                other_data2_loaded: world.battle.sources.other_data.contains(&2)
                    && world.battle.tables.is_some(),
                cursors_running: world.battle.presentation.cursors_running(),
            }),
            script_flags: Some(ScriptFlags {
                intro_low: flag(0x213),
                intro_high: flag(0x214),
                cleanup: flag(0xda),
                pose: flag(0xdb),
                preload_field: flag(0x11a8),
                charge_volty: flag(0x1299),
            }),
            finish: Some(FinishEvidence {
                characters: world
                    .battle
                    .characters
                    .iter()
                    .map(|character| character.finish_character())
                    .collect(),
                field_classes,
                hero_action,
            }),
            controlled_character: Some(BattleId {
                number: u32::from(seed.state.config.current_character()),
                instance: 0,
            }),
            characters: Some(characters),
            party: Some(
                seed.state
                    .config
                    .party_words()
                    .map(|word| PartySlotEvidence {
                        number: word as u16,
                        used: word & 0x10000 != 0,
                    }),
            ),
            world_clock: Some(world.map.world_clock.current() as u32),
            scene_mode: Some(world.battle.scene_mode),
            end: Some(EndEvidence {
                battle_script_live: self
                    .interpreter
                    .slots()
                    .iter()
                    .any(|slot| slot.live() && slot.mode() == 1),
                volty_script_live: volty_script_live(
                    self.interpreter,
                    world
                        .battle
                        .runtime
                        .as_ref()
                        .and_then(|runtime| runtime.pending_volty()),
                ),
                event_return_enabled: seed.state.config.bytes()[2] & 1 != 0,
                field_task_readiness: world.application.task_readiness(2),
                field_fade_complete: world.fade.get(0).is_none_or(|fade| fade.working() & 3 != 1),
                any_fade_working: (0..3)
                    .any(|slot| world.fade.get(slot).is_some_and(|fade| fade.working() != 0))
                    || world
                        .dissolve
                        .as_ref()
                        .is_some_and(|fade| fade.working() != 0)
                    || world.battle.presentation.battle_in_frame().is_some(),
                field_initialized: world.battle_field_step0_finished(),
                battle_settings_locked: world.battle_transition.preparation.decoded.locked(),
            }),
        })
    }

    fn execute(&mut self, effect: &BattleEffect) -> io::Result<BattleReply> {
        self.world.battle.presentation.set_sync(self.sync)?;
        if let Some(reply) = self.world.battle_character_lifecycle_effect(
            self.assets,
            Some(self.interpreter),
            effect,
        )? {
            return Ok(reply);
        }
        if let Some(reply) = self.world.battle_progression_lifecycle_effect(
            self.assets,
            Some(self.interpreter),
            effect,
        )? {
            return Ok(reply);
        }
        if let Some(reply) = self.world.battle_conversation_lifecycle_effect(
            self.assets,
            Some(self.interpreter),
            effect,
            self.sync,
        )? {
            return Ok(reply);
        }
        if let Some(reply) = self.world.battle_presentation_lifecycle_effect(
            self.assets,
            Some(self.interpreter),
            effect,
        )? {
            return Ok(reply);
        }
        self.execute_scene(effect)
    }

    fn publish_state(&mut self, phase: BattlePhase, elapsed: f32) {
        self.world.battle.observed_phase = Some(phase);
        self.world.battle.elapsed = elapsed;
    }
}

impl BattleHost<'_> {
    fn flag(&mut self, number: u32, value: bool) {
        self.interpreter.flags.set(number, value);
        if let Some(seed) = self.world.session_seed.as_mut() {
            seed.state.set_config_event_flag(number, value);
        }
    }

    fn execute_scene(&mut self, effect: &BattleEffect) -> io::Result<BattleReply> {
        use BattleEffect as E;
        match effect {
            E::ConfigFlag { number, value } => self.flag(*number, *value),
            E::AppFlags { byte, clear, set } => match byte {
                AppFlagByte::Flags174 => self.world.application.flags_174 = (self.world.application.flags_174 & !clear) | set,
                AppFlagByte::Flags176 => self.world.application.flags_176 = (self.world.application.flags_176 & !clear) | set,
                AppFlagByte::Flags177 => self.world.system_parameters = system_parameters::SystemParameterState::from_app_flags_177((self.world.system_parameters.app_flags_177() & !clear) | set),
            },
            E::PartyFlag { byte, clear, set } => self.world.session_seed.as_mut().ok_or_else(|| io::Error::other("party flag without persistent state"))?.state.config.update_application_flag_byte(*byte, *clear, *set)?,
            E::ScriptTransitionHalt(halt) => self.world.clock_environment.scripts_halted = *halt,
            E::PushEnvironment(kind) => self.world.battle_push_environment(*kind)?,
            E::PopEnvironment(kind) => self.world.battle_pop_environment(*kind),
            E::ReleaseTalkBustups => {
                // GMCP_Battle2C37AC calls ReleaseAll(0,0), which invokes
                // EraseStart on each live portrait immediately (2EE9F8).
                for slot in 0..crate::message::bustup::SLOTS {
                    self.world.messages.bustup.erase_start(slot, 0.0, 0.0);
                }
                fn remove_tree(host: &mut BattleHost<'_>, actor: ActorId, visited: &mut Vec<ActorId>) -> io::Result<()> {
                    if visited.contains(&actor) || visited.len() >= crate::actors::ACTOR_SLOTS { return Ok(()); }
                    visited.push(actor);
                    let children = host.world.actors.iter().filter_map(|child| match child.attachment {
                        Some(crate::placement::Attachment::CharacterBone { parent, .. }) if parent == actor => Some(child.id),
                        _ => None,
                    }).collect::<Vec<_>>();
                    for child in children { remove_tree(host, child, visited)?; }
                    host.world.remove_actor_with_scripts(host.assets, Some(host.interpreter), actor)?;
                    Ok(())
                }
                for actor in self.world.messages.bustup.take_retired() {
                    remove_tree(self, actor, &mut Vec::new())?;
                }
                self.world.talk.snapshot.bustup = self.world.messages.bustup.publish();
            }
            E::LoadTalk { slot, kind } => {
                if *slot < talk_resources::SLOT_COUNT as u32 {
                    let number = u16::try_from(*kind).map_err(|_| io::Error::other("battle talk kind exceeds native source index"))?;
                    if let Some(span) = self.assets.fixed_message_span(number)? {
                        self.world.sync_talk_window_owner();
                        let result = self.world.talk_resources.load_fixed_at(*slot as u8, number, span, talk_resources::LoadAdmission::Pending);
                        let close = match result {
                            talk_resources::LoadResult::Started { closed_window, .. }
                            | talk_resources::LoadResult::Ready { closed_window }
                            | talk_resources::LoadResult::Refused { closed_window } => closed_window,
                            talk_resources::LoadResult::Reused => false,
                        };
                        if close { self.world.release_talk_window(self.assets); }
                        if !matches!(result, talk_resources::LoadResult::Reused | talk_resources::LoadResult::Refused { .. }) {
                            self.world.battle.sources.talks.insert(*slot, *kind);
                        }
                    }
                }
            }
            E::ReleaseTalk(slot) => self.release_talk(*slot),
            E::ReleaseTalkIfKind { slot, kind } => {
                if self.world.talk_resources.slot(*slot as u8).is_some_and(|source|
                    matches!(source.source, talk_resources::SlotSource::Fixed { number, .. } if u32::from(number) == *kind)) {
                    self.release_talk(*slot);
                }
            }
            E::LoadFaceIcons => {
                self.world.battle.sources.face_icons_requested = true;
                self.world.battle.sources.ready = false;
            }
            E::ColorFade { from, to, frames, slot, flags } => self.world.fade.replace(*slot as usize, crate::fade::ColorFade::new(*from, *to, *frames, *flags, 0)?)?,
            E::StopFade(slot) => {
                self.world.fade.stop(*slot as usize);
                if *slot == 1 { self.world.battle.presentation.stop_battle_in(); }
            }
            E::PauseBgm { slot, frames } => self.world.push_audio_request(audio::AudioRequestKind::BgmPause { bank: *slot as i32, fade: *frames }),
            E::BattleBgm { number } => {
                self.world.push_audio_request(audio::AudioRequestKind::BgmSet { bank: 1, music: u32::from(*number), volume: 0x61a8, field_08: 0, field_0c: 0, flags: 0 });
                self.world.push_audio_request(audio::AudioRequestKind::BgmPlay { bank: 1 });
            }
            E::PlaySe { bank, number } => self.world.push_audio_request(audio::AudioRequestKind::SePlay { bank: *bank as i32, id: *number, packed: 0x5000_0000, positional: false, spatial: None, params: audio::SeParams { p5: 0, p6: 0x70, p7: 0x40, p8: 0 } }),
            E::FadeOutAllSe => self.world.push_audio_request(audio::AudioRequestKind::SeStop { key: 0, mask: 0, fade: 0 }),
            E::DeleteBackgroundData(slot) => {
                // USA DetachData2753F4/275410/275500..275510: an attached
                // primary map owns every mode3 script, including the debug
                // tutorial launcher and ambient music. Retire them before
                // releasing the map and before the scene resumes scripts.
                // Secondary and already-detached data have no such owner.
                if *slot == 0 && self.world.map.slots.slots()[0].status & 0x40 != 0 {
                    // 2754E0..2754F8 stops a kind-2 vibration before StopScript27550C.
                    self.world.vibration.stop_source_kind(2)?;
                    self.world.pending_script_starts.retain(|start| start.mode != map_change::MAP_SCRIPT_MODE);
                    self.interpreter.stop_mode(&mut WorldHost { world: self.world, assets: self.assets }, map_change::MAP_SCRIPT_MODE)?;
                }
                self.world.delete_background_data(*slot as usize)?;
            }
            E::SaveFieldState => self.world.battle_save_field_state()?,
            E::SetTask { number, flags } => { self.world.application.set_process_task(*number, *flags); }
            E::ReleaseTask(number) => {
                // ReleaseProcessTaskNum stops matching windows immediately
                // only for a started raw7 task, before Remove/status9.
                if self.world.application.records.iter().any(|row| row.number == *number && row.status == 7) {
                    self.world.battle_stop_windows_for_task_with_scripts(self.assets, Some(self.interpreter), *number)?;
                }
                self.world.application.publish_releasing(*number as u8);
            }
            E::RunTask { number, flags } => {
                if let Some(row) = self.world.application.records.iter_mut().find(|row| row.number == *number && row.status != 0) {
                    row.flags = *flags;
                    if row.status >= 3 && row.status <= 6 { row.status = 5; }
                }
                if *number == 4 { self.world.battle.scene_mode = 0; }
            }
            E::PublishTaskStarted(number) => {
                if !self.world.application.publish_started(*number as u8) {
                    return Err(io::Error::other("battle task started before its source image was admitted"));
                }
                // As with field/title startup, the admitted source and its
                // running owner now qualify the application task table.
                self.world.application.installed = true;
            }
            E::SettingsLocked(locked) => self.world.battle_transition.preparation.decoded.set_locked(*locked),
            E::StoreBattleMap(map) => self.world.battle_transition.preparation.decoded.settings.map = *map,
            E::LoadMap { map, mode, preload } => self.world.background_load_with_entry(self.assets, self.world.field_origin(), crate::background::BackgroundLoad { slot: *mode as u8, map: u32::from(*map), option: *preload }, 0)?,
            E::SettingMap(argument) => { map_change::setting_map(self.world, self.assets, *argument as u16)?; }
            E::ChangeMap { map, flags } => {
                let slot = self.world.map.slots.slots().iter().position(|slot| slot.map == *map && slot.status != 0).ok_or_else(|| io::Error::other("battle map change has no staged native slot"))?;
                if map_change::change_map(self.world, slot, *flags as u16) != map_change::ChangeMapResult::Started { return Err(io::Error::other("battle map change was refused")); }
            }
            E::FieldPersonMapInOut { mode, sub_mode } => self.world.all_person_map_membership(self.assets, self.interpreter, *mode, *sub_mode != 0)?,
            E::LoadPacking { slot, number } => self.world.request_packing_file(self.assets, usize::from(*slot), *number)?,
            E::ReleasePacking(slot) => { self.world.packing_files.release(usize::from(*slot)); self.assets.set_packing_files(&self.world.packing_files); }
            E::DeleteAllCharacters(mode) => return self.delete_all_characters(*mode),
            E::LoadCharacterFiles { orders } => { self.world.battle.sources.character_orders.extend_from_slice(orders); self.world.battle.sources.ready = false; }
            E::LoadScriptFile(file) => { self.world.script_files.seed(self.world.event_file); self.world.script_files.request(i32::from(*file)); self.world.event_file = self.world.script_files.file(); self.world.event_file_ready_tick = u64::MAX; }
            E::DeleteScriptFile(bank) => {
                if !(0..2).contains(bank) { return Err(io::Error::other("invalid battle script bank release")); }
                if self.world.script_files.selected == *bank as u8 { self.interpreter.stop_loaded_event_scripts(&mut WorldHost { world: self.world, assets: self.assets })?; }
                self.world.script_files.loaded[*bank as usize] = None; self.world.script_files.requested[*bank as usize] = None;
                self.world.event_file = self.world.script_files.file();
            }
            E::SetScriptSubject { mode, script, subject } => {
                if let Some(index) = self.interpreter.slots().iter().position(|slot| slot.live()
                    && i32::from(slot.mode()) == *mode && slot.script_number == *script as u32
                    && slot.defaults.character == 0 && slot.defaults.variant == 0)
                    && let Some(slot) = self.interpreter.slot_mut(index) {
                    // USA3D1C18/+20 reads BtlData+0 only, not its instance+4.
                    slot.values.local[0] = subject.map_or(0, |id| id.number);
                }
            }
            E::StartVoltyScript { user, script } => {
                let result = self.interpreter.set_script_number(&mut WorldHost { world: self.world, assets: self.assets },
                    2, *script as u32, user.number as u16, user.instance as u16, 0.0)?;
                self.world.battle.volty_script_slot = result.slot;
                return Ok(BattleReply::Boolean(result.slot.is_some()));
            }
            E::ClearVoltyScriptFlag4 { .. } => {
                if let Some(index) = self.world.battle.volty_script_slot
                    && let Some(slot) = self.interpreter.slot_mut(index).filter(|slot| slot.live()) {
                    slot.values.mode &= !0x10;
                }
            }
            E::StopScripts { number, mode } => {
                for index in 0..crate::interpreter::SLOT_COUNT {
                    if self.interpreter.slots().get(index).is_some_and(|slot|
                        (*mode < 0 || i32::from(slot.mode()) == *mode)
                        && (*number < 0 || slot.script_number == *number as u32)) {
                        self.interpreter.stop_script_slot(&mut WorldHost { world: self.world, assets: self.assets }, index)?;
                    }
                }
            }
            E::ChangeGameMode(mode) => {
                if *mode == 3 {
                    let background = self.world.background_mode_low6();
                    let accepted = self.world.game_mode.request(3, &mut self.world.application, background);
                    if accepted == game_mode::ModeRequest::Accepted { self.world.battle.scene_mode = 3; self.flag(0, true); }
                    else { self.flag(0, false); }
                } else {
                    self.world.battle.scene_mode = u32::from(*mode);
                    self.flag(0, true);
                }
            }
            E::ClearEquipmentPreload => for slot in 0..self.world.field_party_weapon_preloads.len() { self.world.clear_field_party_weapon_slot(slot); },
            E::HideFieldClass(number) => if let Some(id) = self.world.actors.find(*number, 0)
                && let Some(actor) = self.world.actors.get_mut(id) { actor.render.no_render = true; },
            E::ReleaseEndlessData => self.world.battle_release_endless_data()?,
            E::SelectCamera { kind, number, .. } => {
                let mut source = AssetCameraScene { assets: self.assets, map: self.world.map.data_map(), frame: self.world.map.animation.frame, map_frame: self.world.map.animation.frame };
                let mut scene = camera::CameraScene { source: &mut source, screen: camera::DEFAULT_SCREEN };
                // Battle return's SelectCamera(0, 0) (27A180); see
                // `note_select_camera_outcome` for why nothing refuses it.
                let outcome = self.world.camera_system.apply(crate::camera_runtime::CameraRequest::SelectCamera { selector: *kind, cut: *number }, &mut scene);
                self.world.note_select_camera_outcome(outcome, "battle field return");
            }
            E::DeleteBackgroundCameras => self.world.battle_delete_background_cameras(),
            E::BackgroundCameraByte { offset, value } => self.world.battle_background_camera_byte(*offset, *value)?,
            E::BackgroundFlags { clear, set } => self.world.battle_background_flags(*clear, *set),
            // SetBgDisp2742E0 forwards its byte to SetNoRenderFlag239020.
            // Battle ChangeMapWait passes zero to expose the arena.
            E::SetBackgroundDisplay { selector, value } => self.world.map.visibility.set_display(*selector as usize, *value == 0),
            E::HideLandscapeGroup { kind, count, .. } => for id in 0..*count { self.world.map.landscape_visibility.push(crate::background::LandscapeVisibilityRequest { slot: 0, kind: *kind as u8, id: id as u8, hidden: true }, 1024)?; },
            E::CreateBattleManagers => self.world.battle.managers_present = true,
            E::DeleteBattleManagers => self.world.battle_delete_managers(self.assets, self.interpreter)?,
            E::SetFinishHeld(held) => self.world.battle.finish_held = *held,
            E::StoreFinishWord(word) => self.world.battle.result_word = *word,
            E::Finish(FinishEffect::WriteCountdown(CountdownValue::Known(value))) => {
                self.interpreter.values.set(30, *value as u32, None);
                if let Some(seed) = self.world.session_seed.as_mut() { seed.state.global_values[30] = *value as u32; }
            }
            E::Finish(FinishEffect::WriteCountdown(CountdownValue::UnqualifiedConversion { .. })) => return Err(io::Error::other("non-finite native battle countdown")),
            E::Finish(FinishEffect::AnnulHeroChain) => if let Some(hero) = self.world.battle.characters.iter_mut().find(|character| character.controlled_hero) { hero.action.annul_chain(); },
            E::Finish(FinishEffect::LatchEscaped) => self.world.battle.escaped = true,
            E::LoadTechniqueData => self.world.battle.sources.technique_requested = true,
            E::LoadOtherData(kind) => { self.world.battle.sources.other_data.insert(*kind); }
            E::ReleaseOtherData(kind) => { self.world.battle.sources.other_data.remove(kind); }
            E::ReleaseCharacterParameters(kind) => { self.world.battle.sources.loaded_parameter_kinds.remove(kind); }
            E::ReleaseDataCenterFile(offset) => {
                self.world.battle.sources.released_data_files.insert(*offset);
                if *offset == 0xb8 {
                    self.world.battle.sources.face_icons_requested = false;
                    self.world.battle.sources.face_icons_digest = None;
                }
            }
            E::LoadTexture { bank, number, slot, mask, mode } => { self.world.battle.sources.textures.insert(*slot, (*bank, *number, *mask, *mode)); self.world.battle.sources.ready_textures.remove(slot); self.world.battle.sources.ready = false; }
            E::LoadPaf { slot, member } => { self.world.battle.sources.pafs.insert(*slot, *member); self.world.battle.sources.ready_pafs.remove(slot); self.world.battle.sources.ready = false; }
            E::ReleaseTexture(slot) => { self.world.battle_release_sprite_resource(self.assets, 0x60, *slot)?; }
            E::ReleasePaf(slot) => { self.world.battle_release_sprite_resource(self.assets, 0x61, *slot)?; }
            E::StartFieldFromBattle { map, event } => { self.world.battle.field_return = Some((*map, *event)); self.world.battle.scene_mode = 0; }
            E::SetGameModeTag(tag) => self.world.application.game_mode_tag = *tag,
            E::ClearBackgroundCameraFlags => self.world.battle_clear_background_camera_flags(),
            E::InitializeCharacterAlgorithms => self.world.battle_initialize_character_algorithms(),
            E::StopWindowsForTask(task) => self.world.battle_stop_windows_for_task_with_scripts(self.assets, Some(self.interpreter), *task)?,
            E::ClearFieldPlacementLifeFlag(flag) => if *flag >= 0 { self.flag(*flag as u32, false); },
            E::ClearInitiatingPlacementLifeFlag => self.world.battle_transition.preparation.decoded.settings.field_life_flag = -1,
            other => return Err(io::Error::new(io::ErrorKind::Unsupported, format!("battle lifecycle effect needs its concrete owner: {other:?}"))),
        }
        Ok(BattleReply::Done)
    }

    fn release_talk(&mut self, slot: u32) {
        if slot >= talk_resources::SLOT_COUNT as u32 {
            return;
        }
        self.world.sync_talk_window_owner();
        let released = self.world.talk_resources.release(slot as u8);
        self.world.battle.sources.talks.remove(&slot);
        if released.closed_window {
            self.world.release_talk_window(self.assets);
        }
    }

    fn delete_all_characters(&mut self, mode: i32) -> io::Result<BattleReply> {
        let mut index = self
            .world
            .actors
            .iter()
            .map(|actor| i32::from(actor.id.index))
            .max()
            .unwrap_or(-1);
        // USA282600: descending physical slots, cost2 for mode!=0, loop while
        // cost>=0. DeleteOne returns one plus its recursively deleted clones.
        let mut remaining = if mode != 0 { 2 } else { index };
        while index >= 0 && remaining >= 0 {
            if let Some(id) = self.world.actors.id_at_index(index as usize) {
                let cost = self.world.actors.clone_deletion_order(id).len() as i32;
                if self.world.battle.character(id).is_some() {
                    self.world.battle_delete_character(
                        self.assets,
                        Some(self.interpreter),
                        id,
                        false,
                    )?;
                } else {
                    self.world.remove_actor_with_scripts(
                        self.assets,
                        Some(self.interpreter),
                        id,
                    )?;
                }
                remaining -= cost;
            }
            index -= 1;
        }
        Ok(BattleReply::Integer(i32::from(index >= 0)))
    }
}
