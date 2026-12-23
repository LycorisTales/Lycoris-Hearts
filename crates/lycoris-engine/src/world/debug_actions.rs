//! Debug menu actions and their field consumers.
use super::{
    EventAssets, SessionEvent, World, WorldHost, field_transition_runtime::FieldTransition,
};
use crate::{
    background::BackgroundLoad,
    camera_runtime::CameraSystem,
    commands::request::RequestOrigin,
    debug_actions::{
        DebugFreeCamera, DebugFreeCameraFrame, DebugFreeCameraHud, DebugFreeCameraMarker,
        DebugMenuCommand, DebugRuntimeSnapshot, DebugStandPositions, FREE_CAMERA_FLAG,
        MAP_CHANGE_FLAG, PROCESSING_STATUS_FLAG,
    },
    game_state::ReturnLocation,
    interpreter::{Interpreter, ScriptHost},
    pad::{self, Ps2PadState},
    placement::{Posture, Vector3},
};
use std::io;

impl World {
    pub fn debug_runtime_snapshot(&self) -> DebugRuntimeSnapshot {
        let (walk_freely, avoid_enemies, show_all_friends) = self.debug_native_snapshot_flags();
        DebugRuntimeSnapshot {
            map: self.map.displayed.unwrap_or(0) as u16,
            map_change_pending: self.debug_runtime.native_flags & MAP_CHANGE_FLAG != 0,
            hero_speed_fast: self
                .session_seed
                .as_ref()
                .is_some_and(|seed| seed.state.flags.get(507)),
            free_camera: self.debug_runtime.free_camera.is_some(),
            walk_freely,
            avoid_enemies,
            show_all_friends,
            show_processing_status: self.debug_runtime.native_flags & PROCESSING_STATUS_FLAG != 0,
            // The time action always reads clock zero, regardless of bit 29.
            time: self.debug_clock_parts(),
            time_running: self.map.world_clock.running
                [usize::from(self.map.world_clock.selected & 1)],
            script_file: self.script_files.file().or(self.event_file),
            stand_positions: self.debug_runtime.stand_positions.clone(),
        }
    }

    pub fn apply_debug_menu_command(
        &mut self,
        assets: &mut dyn EventAssets,
        interpreter: &mut Interpreter,
        command: DebugMenuCommand,
    ) -> io::Result<()> {
        match command {
            DebugMenuCommand::ChangeMap(map) => self.debug_request_map(assets, map),
            DebugMenuCommand::ToggleHeroSpeed => {
                // The hero speed change writes saved event flag 507.
                let on = !interpreter.flags.get(507);
                interpreter.flags.set(507, on);
                if let Some(seed) = self.session_seed.as_mut() {
                    seed.state.set_config_event_flag(507, on);
                }
                Ok(())
            }
            DebugMenuCommand::BeginStandPositions => self.debug_begin_stand_positions(assets),
            DebugMenuCommand::PreviewStandPosition(index) => {
                self.debug_preview_stand_position(index);
                Ok(())
            }
            DebugMenuCommand::EndStandPositions { restore } => {
                self.debug_end_stand_positions(restore);
                Ok(())
            }
            DebugMenuCommand::ToggleFreeCamera => self.debug_toggle_free_camera(),
            DebugMenuCommand::ToggleProcessingStatus => {
                self.debug_runtime.native_flags ^= PROCESSING_STATUS_FLAG;
                Ok(())
            }
            DebugMenuCommand::LoadScript { file } => {
                self.debug_menu.set_debug_script_selection(file, None);
                let file = if file == 0 { -1 } else { file };
                ScriptHost::load_script_file(
                    &mut WorldHost {
                        world: self,
                        assets,
                    },
                    file,
                )
            }
            DebugMenuCommand::ExecuteScript { file, script } => {
                self.debug_menu
                    .set_debug_script_selection(file, Some(script));
                // The test script run deletes both slots only on bit 19.
                if self.debug_runtime.native_flags & (1 << 19) != 0 {
                    self.detach_primary_scene(assets, Some(&mut *interpreter))?;
                    for slot in 0..2 {
                        let released = self.delete_background_data(slot)?;
                        if released {
                            self.emit(SessionEvent::MapReleased {
                                tick: self.tick,
                                slot,
                            });
                        }
                    }
                }
                let file = if file == 0 { -1 } else { file };
                ScriptHost::load_script_file(
                    &mut WorldHost {
                        world: self,
                        assets,
                    },
                    file,
                )?;
                let outcome = interpreter.set_script_number(
                    &mut WorldHost {
                        world: self,
                        assets,
                    },
                    1,
                    script,
                    0,
                    0,
                    0.0,
                )?;
                // Starting a script returns a slot >= 0 only if still live.
                if outcome.slot.is_some() {
                    interpreter.flags.set(8000, true);
                    if let Some(seed) = self.session_seed.as_mut() {
                        seed.state.set_config_event_flag(8000, true);
                    }
                }
                Ok(())
            }
            DebugMenuCommand::AddItem(item) => self.debug_add_item(item),
            DebugMenuCommand::AddKeyblade(number) => self.debug_add_keyblade(number),
            DebugMenuCommand::Kh2GrantRecords(set) => {
                for beat in crate::combat::kh2_progress::BEATS {
                    interpreter.flags.set(beat.record, set);
                }
                self.sync_session_seed(&interpreter.flags, interpreter.values.global);
                Ok(())
            }
            DebugMenuCommand::Kh2MaxExperience => {
                // The EXP total the results cap at (`experience.rs`), at
                // byte 0x50 of Jack's record; his level at 0x25 stays.
                const EXPERIENCE_CAP: u32 = 9_999_999;
                if let Some(jack) = self
                    .session_seed
                    .as_mut()
                    .and_then(|seed| seed.state.people.get_mut(1))
                {
                    jack.prefix_mut()[0x50..0x54].copy_from_slice(&EXPERIENCE_CAP.to_le_bytes());
                }
                Ok(())
            }
            DebugMenuCommand::Kh2ToggleStrong => {
                let marker = crate::combat::kh2_progress::STRONG_FROM_START;
                let on = interpreter.flags.get(marker);
                interpreter.flags.set(marker, !on);
                self.sync_session_seed(&interpreter.flags, interpreter.values.global);
                Ok(())
            }
            native => self.apply_debug_native_action(interpreter, native),
        }
    }

    /// Add Item: in the overworld only (no battle, Camp, talk, event or
    /// open window). It runs as the disc's item events do: window 24 (the
    /// item's icon and "Obtained") driven by the field's window step
    /// ([`World::run_debug_item_event`]) with the player held until the window
    /// has stopped. Anything else, or an id outside the item table, sounds
    /// the warning and changes nothing.
    pub(crate) fn debug_add_item(&mut self, item: u32) -> io::Result<()> {
        use crate::debug_actions::{DebugItemEvent, DebugItemStage};
        use crate::world::game_mode::CampSound;
        let in_table = self.session_seed.as_ref().is_some_and(|seed| {
            let bytes = &seed.resources.item_parameters;
            lycoris_formats::item_parameters::ItemParameters::parse(bytes, bytes.len() / 28)
                .is_ok_and(|table| table.record(item).is_ok())
        }) || u16::try_from(item)
            .is_ok_and(crate::combat::kh2_progress::card::is_shown);
        match u16::try_from(item) {
            Ok(item) if in_table && self.debug_item_get_allowed() => {
                self.debug_runtime.item_event = Some(DebugItemEvent {
                    item,
                    stage: DebugItemStage::Start,
                });
            }
            _ => self.play_camp_sound(CampSound::Warning),
        }
        Ok(())
    }

    /// Mod feature `kh2-combo`: Add Item for Keyblade `number` (1 is the
    /// first Keyblade row). A row without a Keyblade, or no Keyblades, sounds
    /// the warning.
    pub(crate) fn debug_add_keyblade(&mut self, number: u32) -> io::Result<()> {
        match self.debug_keyblade_row(number) {
            Some(item) => self.debug_add_item(item),
            None => {
                self.play_camp_sound(crate::world::game_mode::CampSound::Warning);
                Ok(())
            }
        }
    }

    /// The item of Keyblade row `number` (1 is the first), when that row
    /// holds a weapon of the Keyblade class.
    pub(crate) fn debug_keyblade_row(&self, number: u32) -> Option<u32> {
        let keyblades = self.kh2_keyblades()?;
        let item = u32::from(keyblades.first_item) + number.checked_sub(1)?;
        if item > u32::from(keyblades.last_item) {
            return None;
        }
        let seed = self.session_seed.as_ref()?;
        let table = lycoris_formats::item_parameters::ItemParameters::parse(
            &seed.resources.item_parameters,
            1024,
        )
        .ok()?;
        let record = table.record(item).ok()?;
        let bytes = record.bytes();
        let class = ((u16::from_le_bytes([bytes[0x18], bytes[0x19]]) >> 7) & 15) as u8;
        (record.kind() == 1 && class == keyblades.class).then_some(item)
    }

    /// `input_context`'s overworld, without the debug menu that asked.
    fn debug_item_get_allowed(&self) -> bool {
        self.debug_runtime.item_event.is_none()
            && !self.battle.active()
            && !self.game_mode.menu.active
            && !self.field_has_modal_window()
            && !self.talk.runtime.window_open()
            && !self.talk_action_running
            && self.field_active
            && self.map.time_transition.is_none()
            && self.persons.rebuild_stage == 0
            && !self
                .session_seed
                .as_ref()
                .is_some_and(|seed| seed.state.flags.get(0) || seed.state.flags.get(99))
    }

    /// The map change: only stage slot 1 and raise bit 12 here.
    fn debug_request_map(&mut self, assets: &mut dyn EventAssets, map: u16) -> io::Result<()> {
        if self.map.displayed.is_none()
            || self.debug_runtime.native_flags & MAP_CHANGE_FLAG != 0
            || self.map.slots.slots()[1].status & 3 != 0
            || self.fade.get(0).is_some_and(|fade| fade.working() == 1)
            || map >= 1000
        {
            return Ok(());
        }
        if (1..995).contains(&map) && !assets.debug_map_exists(map)? {
            return Ok(());
        }
        self.debug_runtime.native_flags |= MAP_CHANGE_FLAG;
        if map == 0 {
            // Loading reads maptest.dat for map 0 while bit 12 is set. It
            // writes slot 1's map 1000 before the read, then clears bit 12 on
            // failure without deleting the prior slot resource.
            let mut slots = self.map.slots.slots().clone();
            slots[1].map = 1000;
            self.map.slots = crate::background::BackgroundSlots::from_slots(slots);
            self.debug_runtime.native_flags &= !MAP_CHANGE_FLAG;
            self.debug_runtime.map_change_pending = None;
            self.note_once(
                "session.debug.maptest_host_file",
                "Native map0 requested maptest.dat; this runtime has no PS2 HostFS mount, so the map change failed and the current map remains displayed.".to_owned(),
                None,
            );
            return Ok(());
        }
        self.debug_runtime.map_change_pending = Some(map);
        self.background_load(
            assets,
            RequestOrigin {
                tick: self.tick,
                slot: 0,
                mode: 0,
                script: 0,
            },
            BackgroundLoad {
                slot: 1,
                map: u32::from(map),
                option: false,
            },
        )
    }

    /// The game's step 2 consumes the request before step 3.
    /// Called at the same field boundary that owns walked exits.
    pub fn poll_debug_map_change(&mut self) {
        if self.debug_runtime.native_flags & MAP_CHANGE_FLAG == 0 {
            return;
        }
        self.debug_runtime.native_flags &= !MAP_CHANGE_FLAG;
        let map = self
            .debug_runtime
            .map_change_pending
            .take()
            .unwrap_or(self.map.slots.slots()[1].map);
        self.entry_context.set_map(0);
        self.entry_context.set_stand(1);
        self.application.flags_174 |= 1;
        if map == 994 {
            let position = self
                .actors
                .find_any_variant(u32::from(self.policy.current_character))
                .and_then(|id| self.actors.get(id))
                .map(|actor| actor.placement.position.as_array());
            if let (Some(seed), Some(position)) = (self.session_seed.as_mut(), position) {
                seed.state.config.set_return_location(ReturnLocation {
                    map: self.map.displayed.unwrap_or(0),
                    position: position.map(|coordinate| coordinate as i32),
                });
            }
        }
        self.field_transition = Some(FieldTransition {
            state: 1,
            staged_map: Some(u32::from(map)),
            fade_seen_held: false,
            attach_data_held: false,
        });
    }

    fn debug_begin_stand_positions(&mut self, assets: &mut dyn EventAssets) -> io::Result<()> {
        let Some(map) = self.map.displayed.filter(|map| *map != 0) else {
            return Ok(());
        };
        let actor = self
            .actors
            .find_any_variant(u32::from(self.policy.current_character));
        let (saved_position, saved_yaw) =
            actor
                .and_then(|id| self.actors.get(id))
                .map_or(([0.0; 3], 0.0), |actor| {
                    (
                        actor.placement.position.as_array(),
                        actor.placement.posture.yaw,
                    )
                });
        let mut poses = Vec::with_capacity(256);
        for index in 0..256 {
            poses.push(assets.map_stand_position(map, index)?);
        }
        self.debug_runtime.stand_positions = Some(DebugStandPositions {
            selected: 0,
            poses,
            actor,
            saved_position,
            saved_yaw,
        });
        self.debug_runtime.stand_preview_pending = false;
        Ok(())
    }

    fn debug_preview_stand_position(&mut self, index: u8) {
        let Some(stand) = self.debug_runtime.stand_positions.as_mut() else {
            return;
        };
        self.debug_runtime.stand_preview_pending = true;
        let changed = stand.selected != index;
        stand.selected = index;
        let pose = stand
            .poses
            .get(usize::from(index))
            .copied()
            .flatten()
            .filter(|pose| !pose.empty);
        if let (Some(id), Some(pose)) = (stand.actor, pose)
            && let Some(actor) = self.actors.get_mut(id)
        {
            actor.placement.position =
                Vector3::new(pose.authored[0], pose.authored[1], pose.authored[2]);
            let posture = Posture {
                pitch: pose.rotation[0],
                yaw: pose.rotation[1],
                roll: pose.rotation[2],
            };
            actor.placement.posture = posture;
            actor.rotate.set_chara_posture(posture);
        }
        // The game rearms the rail even if the selected table entry is empty.
        if changed {
            self.pending_rail_arm = true;
        }
    }

    /// The stand-position list runs these owners while the field task
    /// remains paused. The caller also invokes this on exit.
    pub fn run_debug_stand_preview(
        &mut self,
        assets: &mut dyn EventAssets,
        interpreter: &mut Interpreter,
        sync: f32,
    ) -> io::Result<crate::interpreter::RunReport> {
        if !std::mem::take(&mut self.debug_runtime.stand_preview_pending) {
            return Ok(crate::interpreter::RunReport {
                tick: self.tick(),
                active: interpreter.active_slots(),
                ..Default::default()
            });
        }
        self.run_background_with_scripts(assets, sync, Some(&mut *interpreter))?;
        self.run_camera(assets, sync)?;
        self.publish_debug_camera_output(sync)?;
        self.run_actor_stages(
            assets,
            sync,
            Some(&mut *interpreter),
            &crate::animation_driver::ENGINE_STAGES[..1],
            false,
        )?;
        let report = interpreter.run(&mut WorldHost {
            world: self,
            assets,
        })?;
        if let Some(value) = self.pending_event_value_17.take() {
            interpreter.values.set(17, value, None);
        }
        for (id, value) in std::mem::take(&mut self.pending_event_values) {
            interpreter.values.set(id, value, None);
        }
        self.run_actor_stages(
            assets,
            sync,
            Some(&mut *interpreter),
            &crate::animation_driver::ENGINE_STAGES[1..],
            true,
        )?;
        self.dispatch_pending_script_starts(assets, interpreter)?;
        Ok(report)
    }

    fn debug_end_stand_positions(&mut self, restore: bool) {
        let Some(stand) = self.debug_runtime.stand_positions.take() else {
            return;
        };
        if restore
            && let Some(id) = stand.actor
            && let Some(actor) = self.actors.get_mut(id)
        {
            actor.placement.position = Vector3::new(
                stand.saved_position[0],
                stand.saved_position[1],
                stand.saved_position[2],
            );
            let posture = Posture::from_yaw(stand.saved_yaw);
            actor.placement.posture = posture;
            actor.rotate.set_chara_posture(posture);
        }
    }

    fn debug_toggle_free_camera(&mut self) -> io::Result<()> {
        if self.debug_runtime.free_camera.take().is_some() {
            self.debug_runtime.native_flags &= !FREE_CAMERA_FLAG;
            // The task's destructor restores the previous active camera.
            let input = self.camera_system.tick_input_for_option(
                0.0,
                self.camera_system.display_option,
                None,
                None,
                None,
            );
            if let Ok(frame) = self.camera_system.system.frame(&input) {
                self.debug_publish_camera(frame);
            }
        } else if self.map.displayed.is_some()
            && self.debug_runtime.native_flags & FREE_CAMERA_FLAG == 0
        {
            let mut lens = *self.camera_system.system.lens();
            lens.field_250 = f32::from_bits(0x4033_3333);
            self.debug_runtime.free_camera = Some(DebugFreeCamera {
                eye: self.camera_system.system.camera_world_position()?,
                target: self.camera_system.system.target().world_position(),
                lens_mode: false,
                lens,
                source_map: self.camera_system.scene_map,
                source_camera: self.camera_system.selected_camera,
                repeat: Default::default(),
                export_number: 1,
                target_alpha: 2.0,
                previous_target: [0.0; 3],
                previous_eye: [0.0; 3],
                marker_quaternion: [0.0, 0.0, 0.0, 1.0],
                cached_marker: DebugFreeCameraMarker {
                    position: self.camera_system.system.target().world_position(),
                    quaternion: [0.0, 0.0, 0.0, 1.0],
                    alpha: 2.0,
                },
                hud: None,
                last_menu_ready: true,
            });
            self.debug_runtime.native_flags |= FREE_CAMERA_FLAG;
            self.publish_debug_camera_output(0.0)?;
        }
        Ok(())
    }

    /// The debug free camera task. It remains runnable during pause, at level
    /// 3 after the scene's managers. Text is submitted before controls,
    /// including when the previous-ready gate returns early.
    pub fn run_debug_free_camera(&mut self, pad: Ps2PadState, sync: f32) {
        let menu_ready = self.debug_menu.is_open();
        let paused = self.in_game_pause.holds_simulation();
        let hide_hud = self.debug_runtime.native_flags & (1 << 27) != 0;
        let (file, script) = self.debug_menu.debug_script_selection();
        let Some(camera) = self.debug_runtime.free_camera.as_mut() else {
            return;
        };
        camera.hud = (!hide_hud
            && (!matches!(
                camera.target_alpha.partial_cmp(&0.0),
                Some(std::cmp::Ordering::Less | std::cmp::Ordering::Equal)
            ) || paused)
            && !menu_ready)
            .then(|| {
                if camera.lens_mode {
                    DebugFreeCameraHud::Lens {
                        roll: camera.lens.roll_214,
                        zoom: camera.lens.scale_254,
                        focus: camera.lens.field_250,
                        focus_depth: camera.lens.distance_244,
                    }
                } else {
                    DebugFreeCameraHud::Position {
                        eye: camera.eye,
                        target: camera.target,
                        scene_cut: file.wrapping_mul(100).wrapping_add(script as i32),
                        export_number: camera.export_number,
                    }
                }
            });
        if camera.source_map != self.camera_system.scene_map
            || camera.source_camera != self.camera_system.selected_camera
        {
            camera.source_map = self.camera_system.scene_map;
            camera.source_camera = self.camera_system.selected_camera;
            camera.eye = self
                .camera_system
                .system
                .camera_world_position()
                .unwrap_or(camera.eye);
            camera.target = self.camera_system.system.target().world_position();
            camera.lens = *self.camera_system.system.lens();
            // The task returns directly. The adoption run does not update
            // previous-ready, repeat, movement or lens mode.
            return;
        }
        let held = if pad.connected { pad.held } else { 0 };
        // With the previous ready state 4, every held button suppresses input
        // until an all-buttons-up sample, so menu presses do not move the copy.
        if camera.last_menu_ready && held != 0 {
            return;
        }
        camera.last_menu_ready = menu_ready;
        let pressed = if pad.connected { pad.pressed } else { 0 };
        let pulse = camera.repeat.window_repeat_with_sync(held, pressed, sync);
        if camera.lens_mode {
            debug_lens_controls(camera, pad, held, pulse, sync);
            if pulse & pad::CIRCLE != 0 {
                let option = self.camera_system.display_option;
                self.camera_system.display_option = option.with_wide_display(!option.widescreen());
                self.policy.widescreen = self.camera_system.display_option.widescreen();
            }
            if pulse & pad::L3 != 0 {
                camera.lens_mode = false;
            }
        } else {
            debug_position_controls(camera, held, sync);
            if pulse & pad::L3 != 0 {
                camera.lens_mode = true;
            }
            if pulse & pad::R3 != 0 {
                // The host file open is allowed to fail. Retain the task's
                // numbering effect and expose that unavailable host operation.
                camera.export_number = camera.export_number.wrapping_add(1);
                self.note_once("session.debug.free_camera_host_export", "The native free camera requested a host0 camera-position export; this runtime has no PS2 HostFS mount.".to_owned(), None);
            }
        }
    }

    /// The free camera target, at level 12 after controls. Pause does not gate
    /// the target. Changes compare lengths, not displacement.
    pub fn run_debug_free_camera_target(&mut self) -> io::Result<()> {
        let Some(camera) = self.debug_runtime.free_camera.as_mut() else {
            return Ok(());
        };
        // The object manager (level 10) caches this pose before the target
        // (level 12) changes its root quaternion; the next paint copies it.
        camera.cached_marker = DebugFreeCameraMarker {
            position: camera.target,
            quaternion: camera.marker_quaternion,
            alpha: camera.target_alpha,
        };
        let target_delta =
            (vector_length(camera.previous_target) - vector_length(camera.target)).abs();
        let eye_delta = (vector_length(camera.previous_eye) - vector_length(camera.eye)).abs();
        let threshold = f32::from_bits(0x3dcc_cccd);
        if target_delta <= threshold && eye_delta <= threshold {
            if !matches!(
                camera.target_alpha.partial_cmp(&0.0),
                Some(std::cmp::Ordering::Less | std::cmp::Ordering::Equal)
            ) {
                camera.target_alpha -= f32::from_bits(0x3d4c_cccd);
            }
        } else {
            camera.target_alpha = 2.0;
            camera.previous_target = camera.target;
            camera.previous_eye = camera.eye;
        }
        let rows = crate::dynamics::quaternion_rows(camera.marker_quaternion, [0.0; 3]);
        let mut euler = crate::node_billboard::matrix_to_euler(&rows);
        euler[1] += f32::from_bits(0x3d23_d70a);
        camera.marker_quaternion = debug_marker_euler(euler)?;
        Ok(())
    }

    /// Coherent next-paint output: the level 8 camera and level 10 cached
    /// marker pose follow controls; the level 12 target's alpha is prepared on
    /// that next paint.
    pub fn debug_free_camera_frame(&self) -> Option<DebugFreeCameraFrame> {
        self.debug_runtime
            .free_camera
            .as_ref()
            .map(|camera| DebugFreeCameraFrame {
                marker_position: camera.cached_marker.position,
                marker_quaternion: camera.cached_marker.quaternion,
                marker_alpha: camera.target_alpha,
                hud: camera.hud,
            })
    }

    /// Replace only the visible active-camera output. The scene camera keeps
    /// its own animation/rail state and is restored by the task destructor.
    pub fn publish_debug_camera_output(&mut self, sync: f32) -> io::Result<()> {
        let Some(camera) = self.debug_runtime.free_camera.as_mut() else {
            return Ok(());
        };
        let source_lens = self.camera_system.system.lens();
        camera.lens.angle_260 = source_lens.angle_260;
        camera.lens.ratio_27c = source_lens.ratio_27c;
        camera.lens.scale_258 = source_lens.scale_258;
        let mut system = CameraSystem::new();
        *system.lens_mut() = camera.lens;
        system.set_camera_position(camera.eye);
        system.set_target_position(camera.target);
        let input = self.camera_system.tick_input_for_option(
            sync,
            self.camera_system.display_option,
            None,
            None,
            None,
        );
        match system.frame(&input) {
            Ok(frame) => {
                camera.lens = *system.lens();
                self.debug_publish_camera(frame);
            }
            Err(error) => self.note_once(
                "session.debug.free_camera_frame_refused",
                error.to_string(),
                None,
            ),
        }
        Ok(())
    }

    /// Lens on the active game camera, including the temporary copied camera.
    pub fn active_camera_lens(&self) -> &crate::camera_runtime::CameraLens {
        self.debug_runtime
            .free_camera
            .as_ref()
            .map_or_else(|| self.camera_system.system.lens(), |camera| &camera.lens)
    }

    fn debug_publish_camera(&mut self, frame: crate::camera_runtime::CameraFrame) {
        self.camera_system.frame = Some(frame);
        self.camera.position = Vector3::new(frame.eye[0], frame.eye[1], frame.eye[2]);
        self.camera.target = Vector3::new(frame.target[0], frame.target[1], frame.target[2]);
        self.camera.fov = frame.angle_260;
        self.camera.widescreen = self.camera_system.display_option.widescreen();
    }
}

fn vector_length(value: [f32; 3]) -> f32 {
    ((value[0] * value[0] + value[1] * value[1]) + value[2] * value[2]).sqrt()
}

/// The quaternion from Euler angles uses the table trig and signed X/Y axes.
fn debug_marker_euler(euler: [f32; 3]) -> io::Result<[f32; 4]> {
    let normalize = |value: [f32; 4]| {
        let scale = 1.0
            / (value[0] * value[0]
                + value[1] * value[1]
                + value[2] * value[2]
                + value[3] * value[3])
                .sqrt();
        value.map(|lane| lane * scale)
    };
    let rotate = |axis: [f32; 3], angle: f32| -> io::Result<[f32; 4]> {
        let [cosine, sine] = crate::head_look::precious_sincos(0.5 * angle)?;
        Ok(normalize([
            axis[0] * sine,
            axis[1] * sine,
            axis[2] * sine,
            cosine,
        ]))
    };
    let x = rotate([-1.0, 0.0, 0.0], euler[0])?;
    let y = rotate([0.0, -1.0, 0.0], euler[1])?;
    let z = rotate([0.0, 0.0, 1.0], euler[2])?;
    Ok(normalize(crate::dynamics::quaternion_multiply(
        crate::dynamics::quaternion_multiply(x, y),
        z,
    )))
}

fn sub(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    std::array::from_fn(|i| a[i] - b[i])
}
fn add(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    std::array::from_fn(|i| a[i] + b[i])
}
fn yaw(vector: [f32; 3], angle: f32) -> [f32; 3] {
    let [cos, sin] = crate::particles::math::fast_sincos(angle);
    [
        vector[0] * cos + vector[2] * sin,
        vector[1],
        vector[0] * -sin + vector[2] * cos,
    ]
}

fn debug_position_controls(camera: &mut DebugFreeCamera, held: u16, sync: f32) {
    let before_eye = camera.eye;
    let before_target = camera.target;
    let mut target = sub(before_target, before_eye);
    let mut eye = sub(before_eye, before_target);
    let distance = (target[0] * target[0] + target[1] * target[1] + target[2] * target[2]).sqrt();
    let ratio = distance / 9000.0;
    let look = if distance == 0.0 {
        [0.0; 3]
    } else {
        target.map(|lane| lane / distance)
    };
    let control = |negative, positive| {
        if held & negative != 0 {
            -1.0
        } else if held & positive != 0 {
            1.0
        } else {
            0.0
        }
    };
    let target_turn = control(pad::SQUARE, pad::CIRCLE);
    let eye_turn = -control(pad::LEFT, pad::RIGHT);
    if target_turn != 0.0 {
        target = yaw(target, 0.01 * sync * target_turn);
    }
    if eye_turn != 0.0 {
        eye = yaw(eye, 0.01 * sync * eye_turn);
    }
    target[1] += 48.0 * ratio * sync * control(pad::TRIANGLE, pad::CROSS);
    eye[1] += 48.0 * ratio * sync * control(pad::UP, pad::DOWN);
    let target_forward = -control(pad::R1, pad::R2) * 64.0 * ratio * sync;
    let eye_forward = -control(pad::L1, pad::L2) * 64.0 * ratio * sync;
    for lane in 0..3 {
        target[lane] += look[lane] * target_forward;
        eye[lane] += look[lane] * eye_forward;
    }
    if held
        & (pad::SQUARE
            | pad::CIRCLE
            | pad::TRIANGLE
            | pad::CROSS
            | pad::R1
            | pad::R2
            | pad::LEFT
            | pad::RIGHT
            | pad::UP
            | pad::DOWN
            | pad::L1
            | pad::L2)
        != 0
    {
        camera.target = add(before_eye, target);
        camera.eye = add(before_target, eye);
    }
}

fn debug_lens_controls(
    camera: &mut DebugFreeCamera,
    pad: Ps2PadState,
    held: u16,
    pulse: u16,
    sync: f32,
) {
    let rate = if held & crate::pad::R1 != 0 { 4.0 } else { 1.0 };
    let control = |negative, positive| {
        if pulse & negative != 0 {
            -1.0
        } else if pulse & positive != 0 {
            1.0
        } else {
            0.0
        }
    };
    camera.lens.field_250 += 0.01 * sync * rate * control(crate::pad::LEFT, crate::pad::RIGHT);
    camera.lens.scale_254 += 0.01 * sync * rate * control(crate::pad::UP, crate::pad::DOWN);
    let distance = if held & crate::pad::TRIANGLE != 0 {
        -1.0
    } else if held & crate::pad::CROSS != 0 {
        1.0
    } else {
        0.0
    };
    camera.lens.distance_244 += 0.5 * sync * rate * distance;
    if pulse & crate::pad::L1 != 0 {
        camera.lens.manager_3e0 = !camera.lens.manager_3e0;
    }
    if pulse & crate::pad::L2 != 0 {
        camera.lens.manager_3e1 = !camera.lens.manager_3e1;
    }
    if pulse & crate::pad::R2 != 0 {
        camera.lens.track_3de = !camera.lens.track_3de;
    }
    let x = pad.native_stick_position()[0];
    if x.abs() >= 25.0 {
        camera.lens.roll_214 += f32::from_bits(0x3c8e_fa35) * (x / 128.0);
    }
    if pulse & crate::pad::R3 != 0 {
        camera.lens.roll_214 = 0.0;
        camera.lens.scale_254 = 1.0;
    }
}

#[cfg(test)]
#[path = "../../tests/unit/world/debug_actions/tests.rs"]
mod tests;
