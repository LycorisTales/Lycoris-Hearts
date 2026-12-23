//! Area08 tactics window and its own saved clock environment.
//! All tables, PAF sequences and text are loaded before Run.
use super::*;
use crate::{
    combat::{
        action::{ItemUse, ailment_can_item},
        presentation::BattlePrimitiveFrame,
        runtime::{BattleId, BattlePhase},
        tactics_presentation::*,
    },
    interpreter::Interpreter,
};
use lycoris_formats::{
    apc::ApcLimits,
    battle_sets::{BattleSetFile, BattleSetKind},
    item_parameters::ItemParameters,
};
use std::mem::size_of;

#[serde_with::serde_as]
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct TacticsPause {
    clock_enabled: bool,
    map_halt: u8,
    camera_halted: bool,
    scripts_halted: bool,
    #[serde_as(as = "[_; crate::actors::ACTOR_SLOTS]")]
    actor_halts: [u8; crate::actors::ACTOR_SLOTS],
    windows: Vec<(u32, u8)>,
    resume_time: bool,
    pause_byte: u8,
}
impl TacticsPause {
    pub fn retained_bytes(&self) -> usize {
        self.windows.capacity() * size_of::<(u32, u8)>()
    }
    pub fn fold_digest(&self, fold: &mut impl FnMut(u32)) {
        for v in [
            u32::from(self.clock_enabled),
            u32::from(self.map_halt),
            u32::from(self.camera_halted),
            u32::from(self.scripts_halted),
            u32::from(self.resume_time),
            u32::from(self.pause_byte),
        ] {
            fold(v)
        }
        for halt in self.actor_halts {
            fold(u32::from(halt));
        }
        fold(self.windows.len() as u32);
        for (id, status) in &self.windows {
            fold(*id);
            fold(u32::from(*status));
        }
    }
}

fn invalid(message: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}

struct TacticsBridge<'a> {
    world: &'a mut World,
    assets: &'a mut dyn EventAssets,
    interpreter: &'a mut Interpreter,
    own_status: u8,
}
impl TacticsPresentationHost for TacticsBridge<'_> {
    fn wide(&self) -> bool {
        self.world.display_option().widescreen()
    }
    fn paf(&mut self, member: u16) -> io::Result<Arc<lycoris_formats::paf::Paf>> {
        self.world.battle_revised_paf_member(0x18, member)
    }
    fn paf_offset(&mut self, member: u16) -> io::Result<i16> {
        self.world.battle_tactics_paf_offset(member)
    }
    fn execute(&mut self, command: TacticsWindowCommand) -> io::Result<()> {
        match command {
            TacticsWindowCommand::Pause(pause) => self
                .world
                .set_battle_tactics_pause(pause, self.own_status)?,
            TacticsWindowCommand::DeleteConversation { paused } => self
                .world
                .battle_delete_showing_conversation(self.assets, Some(self.interpreter), paused)?,
            TacticsWindowCommand::SelectItem(item) => {
                self.interpreter.values.global[88] = u32::from(item)
            }
            TacticsWindowCommand::Formation { leader, number } => {
                self.world.battle_start_formation_with_scripts(
                    self.assets,
                    number,
                    leader,
                    self.interpreter,
                )?;
            }
            TacticsWindowCommand::Item { user, item, marker } => {
                let mut request = ItemUse {
                    number: u32::from(item.number),
                    target_type: 1,
                    motion_variant: 0,
                    target: None,
                    revive_identity: None,
                };
                match item.use_style {
                    4 => {}
                    3 | 2 => {
                        let Some(marker) = marker else { return Ok(()) };
                        let actor = self.world.battle.identity(BattleId {
                            number: u32::from(marker.character),
                            instance: u32::from(marker.instance),
                        });
                        if item.use_style == 2 && item.special_effect & 0xfff == 0x7c {
                            // Revive requires an absent battle character, not a dead live object.
                            if actor.is_some() {
                                return Ok(());
                            }
                            request.target_type = 4;
                            request.revive_identity = Some((marker.character, marker.instance));
                        } else {
                            let Some(actor) = actor.filter(|id| {
                                self.world.battle.character(*id).is_some_and(|c| c.live())
                            }) else {
                                return Ok(());
                            };
                            request.target_type = 3;
                            request.target = Some(actor);
                        }
                    }
                    _ => return Ok(()),
                }
                self.world.battle_use_item(
                    self.assets,
                    user,
                    request,
                    &mut self.interpreter.random,
                )?;
            }
            TacticsWindowCommand::Tactic {
                sender,
                number,
                recipient,
                marker,
            } => {
                let tables = self.world.battle_effect_tables()?;
                let file = BattleSetFile::parse(
                    &tables.tactics,
                    BattleSetKind::Tactics,
                    ApcLimits::default(),
                )?;
                let metadata = file
                    .tactics_metadata(u16::from(number))
                    .copied()
                    .ok_or_else(|| invalid("tactics window selection has no authored APT"))?;
                if (metadata.value_11 == 0) != recipient.is_some()
                    || matches!(metadata.value_12, 1 | 2) != marker.is_some()
                {
                    return Ok(());
                }
                let live = |row: TacticsCharacterRow| {
                    self.world
                        .battle
                        .identity(BattleId {
                            number: u32::from(row.character),
                            instance: u32::from(row.instance),
                        })
                        .filter(|id| self.world.battle.character(*id).is_some_and(|c| c.live()))
                };
                let recipient_id = recipient.and_then(live);
                let marker_id = marker.and_then(live);
                if recipient.is_some() && recipient_id.is_none()
                    || marker.is_some() && marker_id.is_none()
                    || number == 3 && recipient_id == marker_id
                {
                    return Ok(());
                }
                self.world.battle_start_tactics(
                    self.assets,
                    sender,
                    number,
                    recipient_id,
                    marker_id,
                    &mut self.interpreter.random,
                )?;
            }
            TacticsWindowCommand::Sound(sound) => {
                let id = match sound {
                    TacticsSound::Cursor => 0,
                    TacticsSound::Ok => 1,
                    TacticsSound::Cancel => 2,
                    TacticsSound::Warning => 3,
                    TacticsSound::Page | TacticsSound::Open => 15,
                };
                self.world
                    .push_audio_request(audio::AudioRequestKind::SePlay {
                        bank: 0,
                        id,
                        packed: 0,
                        positional: false,
                        in_world: false,
                        spatial: None,
                        params: audio::SeParams {
                            p5: 0,
                            p6: 112,
                            p7: 64,
                            p8: 0,
                        },
                    });
            }
        }
        Ok(())
    }
}

struct AnalysisBridge<'a> {
    world: &'a mut World,
    assets: &'a mut dyn EventAssets,
    own_status: u8,
}
impl TacticsPresentationHost for AnalysisBridge<'_> {
    fn wide(&self) -> bool {
        self.world.display_option().widescreen()
    }
    fn paf(&mut self, member: u16) -> io::Result<Arc<lycoris_formats::paf::Paf>> {
        self.world.battle_revised_paf_member(0x18, member)
    }
    fn paf_offset(&mut self, member: u16) -> io::Result<i16> {
        self.world.battle_tactics_paf_offset(member)
    }
    fn execute(&mut self, command: TacticsWindowCommand) -> io::Result<()> {
        match command {
            TacticsWindowCommand::Pause(value) => {
                self.world.set_battle_menu_pause(value, self.own_status, 4)
            }
            TacticsWindowCommand::DeleteConversation { paused } => self
                .world
                .battle_delete_showing_conversation(self.assets, None, paused),
            _ => Err(invalid("Analyze emitted a non-native tactics action")),
        }
    }
}

/// FrameIn only lays out its windows; it sends no window commands.
struct FrameInBridge<'a> {
    world: &'a World,
}
impl TacticsPresentationHost for FrameInBridge<'_> {
    fn wide(&self) -> bool {
        self.world.display_option().widescreen()
    }
    fn paf(&mut self, member: u16) -> io::Result<Arc<lycoris_formats::paf::Paf>> {
        self.world.battle_revised_paf_member(0x18, member)
    }
    fn paf_offset(&mut self, member: u16) -> io::Result<i16> {
        self.world.battle_tactics_paf_offset(member)
    }
    fn execute(&mut self, _command: TacticsWindowCommand) -> io::Result<()> {
        Err(invalid("tactics FrameIn sent a window command"))
    }
}

impl World {
    /// The chosen layout's raw Kods alias, whose low signed halfword is the X
    /// offset. No second table, or nothing loaded, gives zero.
    pub(super) fn battle_tactics_paf_offset(&self, member: u16) -> io::Result<i16> {
        if !self.display_option().widescreen() {
            return Ok(0);
        }
        let archive = self
            .script_sprites
            .prepared_paf(0x18)
            .ok_or_else(|| invalid("battle layout alias requires prepared PAF slot 24"))?;
        let kods = archive.kods()?;
        let mut selected = usize::from(member);
        if let Some(next) = member.checked_add(1)
            && usize::from(next) < kods.count
            && archive
                .member(usize::from(next), &lycoris_formats::paf::Limits::default())?
                .is_some()
        {
            selected = usize::from(next);
        }
        if selected >= kods.count || !kods.has_second_table {
            return Ok(0);
        }
        Ok(kods.raw(selected, true)? as i16)
    }
    pub(super) fn battle_analysis_window_message(&mut self, message: u32) -> io::Result<i32> {
        self.battle_analysis_window_message_with_assets(&mut NoAssets, message)
    }
    /// Message 1 only creates the window; its own Init Run pauses the battle
    /// menu. Setting the parameter only stores the subject.
    pub(super) fn battle_analysis_window_message_with_assets(
        &mut self,
        assets: &mut dyn EventAssets,
        message: u32,
    ) -> io::Result<i32> {
        if message == 1 {
            if self.battle.presentation.analysis.is_none() {
                self.battle.presentation.analysis = Some(AnalysisWindowManager::default());
                self.battle.presentation.analysis_result = -1;
            }
            return Ok(self.messages.obi_window_result);
        }
        if message == 2 {
            // Message 2 unlinks and destroys the process after End. Its
            // manager destructor deletes all linked children immediately,
            // including any prior frame-out exits.
            self.set_battle_menu_pause(false, 0, 4)?;
            self.battle.presentation.analysis = None;
            self.battle.presentation.analysis_result = -1;
            return Ok(self.messages.obi_window_result);
        }
        if message == 12
            && self
                .battle
                .presentation
                .analysis
                .as_mut()
                .is_some_and(AnalysisWindowManager::frame_out)
        {
            self.set_battle_menu_pause(false, 0, 4)?;
        }
        let Some(manager) = self.battle.presentation.analysis.as_mut() else {
            self.messages.obi_window_result = -1;
            self.messages.windows.result = -1;
            return Ok(-1);
        };
        match message {
            3 => manager.shown = true,
            4 => manager.shown = false,
            5 => self.messages.obi_window_result = manager.result,
            8 => manager.stopped = true,
            9 => manager.stopped = false,
            // Analyze's Restart does nothing; only FrameIn frames it in.
            11 => manager.request_frame_in(),
            12 => {}
            13 => {
                self.messages.obi_window_result =
                    i32::from(manager.shown) | (i32::from(manager.stopped) << 1)
            }
            _ => {}
        }
        if message == 11 {
            // FrameIn runs inside the message, even for a stopped window.
            let sync = self.battle.presentation.sync();
            self.take_battle_analysis_frame_in(assets, sync)?;
        }
        if let Some(manager) = self.battle.presentation.analysis.as_ref() {
            self.battle.presentation.analysis_result = manager.result;
        }
        self.messages.windows.result = self.messages.obi_window_result;
        Ok(self.messages.obi_window_result)
    }

    /// The data battle menu windows build from: the battle tables and the
    /// window layouts in PAF slot 0x18.
    fn battle_window_data_ready(&self) -> bool {
        self.battle.tables.is_some() && self.script_sprites.prepared_paf(0x18).is_some()
    }

    /// Takes a waiting Analyze FrameIn once the window has loaded and its
    /// data is in, whether or not the window is stopped.
    fn take_battle_analysis_frame_in(
        &mut self,
        assets: &mut dyn EventAssets,
        sync: f32,
    ) -> io::Result<()> {
        if !self.battle_window_data_ready()
            || !self
                .battle
                .presentation
                .analysis
                .as_ref()
                .is_some_and(|manager| {
                    manager.pending_frame() && manager.stage == WindowStage::Loaded
                })
        {
            return Ok(());
        }
        let Some(mut manager) = self.battle.presentation.analysis.take() else {
            return Ok(());
        };
        let result = (|| {
            let facts = self.battle_analysis_facts(manager.character, manager.instance)?;
            let tables = self.battle_effect_tables()?;
            manager.admit(
                tables.battle_window_native.clone(),
                tables.battle_window_text.clone(),
            )?;
            let own_status = u8::from(manager.shown) | (u8::from(manager.stopped) << 1);
            manager.frame_in(
                facts,
                sync,
                &mut AnalysisBridge {
                    world: self,
                    assets,
                    own_status,
                },
            )
        })();
        self.battle.presentation.analysis_result = manager.result;
        self.battle.presentation.analysis = Some(manager);
        result
    }

    /// Takes a FrameOut that waited for the window to load.
    fn retry_battle_analysis_frame_out(&mut self) -> io::Result<()> {
        if self
            .battle
            .presentation
            .analysis
            .as_mut()
            .is_some_and(|manager| manager.frame == WindowFrame::PendingOut && manager.frame_out())
        {
            self.set_battle_menu_pause(false, 0, 4)?;
        }
        Ok(())
    }
    pub(super) fn battle_analysis_window_parameter(
        &mut self,
        parameter: &crate::message::window::WindowParam,
    ) -> io::Result<()> {
        let crate::message::window::WindowParam::BattleAnalysis { character, variant } = parameter
        else {
            return Ok(());
        };
        if self.battle.presentation.analysis.is_none() {
            return Ok(());
        }
        let tables = self.battle_effect_tables()?;
        let manager = self
            .battle
            .presentation
            .analysis
            .as_mut()
            .ok_or_else(|| io::Error::other("Analyze window closed during data load"))?;
        manager.set_parameter(*character, *variant);
        manager.admit(
            tables.battle_window_native.clone(),
            tables.battle_window_text.clone(),
        )
    }
    fn battle_analysis_facts(
        &self,
        character: u16,
        instance: u16,
    ) -> io::Result<Option<AnalysisDataFrame>> {
        let Some(id) = self.battle.identity(BattleId {
            number: u32::from(character),
            instance: u32::from(instance),
        }) else {
            return Ok(None);
        };
        let Some(live) = self
            .battle
            .character(id)
            .filter(|character| character.live())
        else {
            return Ok(None);
        };
        let tables = self.battle_effect_tables()?;
        let bytes = tables
            .battle_window_native
            .get(0x3260 - 0x2cc0..0x3260 - 0x2cc0 + 28)
            .ok_or_else(|| invalid("Analyze source effect-pair table is absent"))?;
        let pairs = std::array::from_fn(|i| [bytes[2 * i], bytes[2 * i + 1]]);
        let item_table = ItemParameters::parse(&tables.item_parameters, 1024)?;
        let weapon = self
            .battle
            .parameters
            .get(&id)
            .and_then(|parameters| parameters.equipment[0])
            .map(|item| {
                item_table
                    .record(u32::from(item))
                    .map(|row| row.special_effect())
            })
            .transpose()?;
        let special_effects = self
            .battle
            .plugins
            .get(&id)
            .filter(|plugin| plugin.ids[3] == 0x401)
            .and_then(|plugin| plugin.ai_aux.attack_select.as_ref())
            .map_or(0, |selection| {
                selection.analyze_special_effect_mask(
                    &pairs,
                    weapon,
                    live.active_effects.contains(&0xc018),
                )
            });
        Ok(Some(AnalysisDataFrame {
            row: self.battle_tactics_row(BattleId::from(live.order), None)?,
            level: live.damage_stats.level,
            hidden_hp: live.order.flags.invulnerable(),
            defence_element: live.damage_stats.defence_element,
            special_effects,
        }))
    }
    fn run_battle_analysis_window(
        &mut self,
        assets: &mut dyn EventAssets,
        pad: crate::pad::Ps2PadState,
        sync: f32,
        interpreter: Option<&mut Interpreter>,
    ) -> io::Result<()> {
        // A waiting FrameIn or FrameOut is retried before a stopped window
        // returns.
        self.take_battle_analysis_frame_in(assets, sync)?;
        self.retry_battle_analysis_frame_out()?;
        let Some(mut manager) = self.battle.presentation.analysis.take() else {
            return Ok(());
        };
        let window_run = !manager.stopped && manager.stage == WindowStage::Loaded;
        let result = (|| {
            if manager.stopped {
                return Ok(());
            }
            let own_status = u8::from(manager.shown) | (u8::from(manager.stopped) << 1);
            match manager.stage {
                WindowStage::Init => {
                    // Init pauses the battle menu, which finishes a showing
                    // banter line through the script owner.
                    self.battle_delete_showing_conversation(assets, interpreter, true)?;
                    self.set_battle_menu_pause(true, own_status, 4)?;
                    manager.paused = true;
                    manager.result = 0;
                    manager.stage = WindowStage::Loading;
                    return Ok(());
                }
                WindowStage::Loading => {
                    if self.battle_window_data_ready() {
                        let facts =
                            self.battle_analysis_facts(manager.character, manager.instance)?;
                        let tables = self.battle_effect_tables()?;
                        manager.admit(
                            tables.battle_window_native.clone(),
                            tables.battle_window_text.clone(),
                        )?;
                        manager.load(
                            facts,
                            sync,
                            &mut AnalysisBridge {
                                world: self,
                                assets,
                                own_status,
                            },
                        )?;
                    }
                    return Ok(());
                }
                WindowStage::Loaded => {}
            }
            let facts = self.battle_analysis_facts(manager.character, manager.instance)?;
            let mut host = AnalysisBridge {
                world: self,
                assets,
                own_status,
            };
            manager.run(facts, pad.pressed, sync, &mut host)
        })();
        if result.is_ok() && window_run && !manager.has_windows() {
            // A Run with no child windows left ends the window process, so
            // the next Start opens a fresh window.
            self.set_battle_menu_pause(false, 0, 4)?;
            self.battle.presentation.analysis = None;
            self.battle.presentation.analysis_result = -1;
            return Ok(());
        }
        self.battle.presentation.analysis_result = manager.result;
        self.battle.presentation.analysis = Some(manager);
        result
    }
    /// Whether the tactics window is busy: its message-5 status is 2, else a
    /// live Analyze window's message-5 status is still 0 (an absent window
    /// answers -1). The battle loop's clock holds on either, so Analyze also
    /// stops clock-driven Auto Cure.
    pub(crate) fn battle_tactics_window_doing(&self) -> bool {
        self.battle
            .presentation
            .tactics
            .as_ref()
            .is_some_and(|manager| manager.paused)
            || self
                .battle
                .presentation
                .analysis
                .as_ref()
                .is_some_and(|manager| manager.result == 0)
    }

    /// The pad's 3EA/3EB messages have null parameters; the quick menu reads the live pad.
    pub(crate) fn battle_tactics_command(
        &mut self,
        _assets: &mut dyn EventAssets,
        item_orders: bool,
        _dpad: u16,
        _sync: f32,
    ) -> io::Result<()> {
        self.battle_tactics_window_message(if item_orders { 0x3ea } else { 0x3eb })?;
        Ok(())
    }

    pub(super) fn battle_tactics_window_message(&mut self, message: u32) -> io::Result<i32> {
        if message == 1 {
            self.battle
                .presentation
                .tactics
                .get_or_insert_with(TacticsWindowManager::default);
            return Ok(self.messages.obi_window_result);
        }
        if message == 2 {
            // End destroys the facade and its entire linked child list;
            // FrameOut below leaves those children owned by this manager.
            self.set_battle_tactics_pause(false, 0)?;
            self.battle.presentation.tactics = None;
            self.battle.presentation.tactics_result = -1;
            return Ok(self.messages.obi_window_result);
        }
        if message == 12
            && self
                .battle
                .presentation
                .tactics
                .as_mut()
                .is_some_and(TacticsWindowManager::frame_out)
        {
            self.set_battle_tactics_pause(false, 0)?;
        }
        let Some(manager) = self.battle.presentation.tactics.as_mut() else {
            self.messages.obi_window_result = -1;
            self.messages.windows.result = -1;
            return Ok(-1);
        };
        match message {
            3 => manager.shown = true,
            4 => manager.shown = false,
            5 => self.messages.obi_window_result = manager.result,
            8 => manager.stopped = true,
            9 => manager.stopped = false,
            10 => manager.restart(),
            11 => manager.request_frame_in(),
            12 => {}
            13 => {
                self.messages.obi_window_result =
                    i32::from(manager.shown) | (i32::from(manager.stopped) << 1)
            }
            _ => manager.request(message),
        }
        if message == 11 {
            // FrameIn runs inside the message, even for a stopped window.
            let sync = self.battle.presentation.sync();
            self.take_battle_tactics_frame_in(sync)?;
        }
        if let Some(manager) = self.battle.presentation.tactics.as_ref() {
            self.battle.presentation.tactics_result = manager.result;
        }
        self.messages.windows.result = self.messages.obi_window_result;
        Ok(self.messages.obi_window_result)
    }

    /// Takes a waiting FrameIn once the window has loaded and its data is
    /// in, whether or not the window is stopped.
    fn take_battle_tactics_frame_in(&mut self, sync: f32) -> io::Result<()> {
        if !self.battle_window_data_ready()
            || !self
                .battle
                .presentation
                .tactics
                .as_ref()
                .is_some_and(|manager| {
                    manager.pending_frame() && manager.stage == WindowStage::Loaded
                })
        {
            return Ok(());
        }
        let Some(mut manager) = self.battle.presentation.tactics.take() else {
            return Ok(());
        };
        let result = (|| {
            let facts = self.battle_tactics_frame_in_facts(&manager.party_rows())?;
            let tables = self.battle_effect_tables()?;
            manager.admit_descriptors(tables.battle_window_descriptors.clone())?;
            manager.admit_text(tables.battle_window_text.clone());
            manager.admit_native(tables.battle_window_native.clone())?;
            manager.frame_in(&facts, sync, &mut FrameInBridge { world: &*self })
        })();
        self.battle.presentation.tactics = Some(manager);
        result
    }

    /// Takes a FrameOut that waited for the window to load.
    fn retry_battle_tactics_frame_out(&mut self) -> io::Result<()> {
        if self
            .battle
            .presentation
            .tactics
            .as_mut()
            .is_some_and(|manager| manager.frame == WindowFrame::PendingOut && manager.frame_out())
        {
            self.set_battle_tactics_pause(false, 0)?;
        }
        Ok(())
    }

    fn set_battle_tactics_pause(&mut self, pause: bool, own_status: u8) -> io::Result<()> {
        self.set_battle_menu_pause(pause, own_status, 0x15)
    }
    fn set_battle_menu_pause(&mut self, pause: bool, own_status: u8, owner: u16) -> io::Result<()> {
        if pause {
            if (if owner == 4 {
                &self.battle.presentation.analysis_pause
            } else {
                &self.battle.presentation.tactics_pause
            })
            .is_some()
            {
                return Ok(());
            }
            let mut ids = self.messages.open_windows.clone();
            ids.extend(
                self.battle
                    .presentation
                    .windows
                    .keys()
                    .map(|id| u32::from(*id)),
            );
            ids.push(u32::from(owner));
            if self.battle.presentation.analysis.is_some() {
                ids.push(4);
            }
            if self.battle.presentation.tactics.is_some() {
                ids.push(0x15);
            }
            ids.sort_unstable();
            ids.dedup();
            let mut statuses = Vec::with_capacity(ids.len());
            for id in ids {
                if id == u32::from(owner) {
                    statuses.push((id, own_status));
                    continue;
                }
                if matches!(id, 4 | 8 | 0xe | 0x10 | 0x15 | 0x1b) {
                    let status = self.battle_window_message(id as u16, 13)?;
                    if status >= 0 {
                        statuses.push((id, status as u8));
                        self.battle_window_message(id as u16, 8)?;
                    }
                } else {
                    if id == 25 {
                        self.obi_send(13);
                    } else {
                        self.window_send(id, 13, None);
                    }
                    if self.messages.obi_window_result >= 0 {
                        statuses.push((id, self.messages.obi_window_result as u8));
                        if id == 25 {
                            self.obi_send(8);
                        } else {
                            self.window_send(id, 8, None);
                        }
                    }
                }
            }
            let pause_byte = *self.stick_as_dpad_mut();
            let saved = TacticsPause {
                clock_enabled: self.map.world_clock.enabled,
                map_halt: self.map.animation.halt_byte(),
                camera_halted: self.clock_environment.camera_halted,
                scripts_halted: self.clock_environment.scripts_halted,
                actor_halts: std::array::from_fn(|index| {
                    self.actors
                        .id_at_index(index)
                        .and_then(|id| self.actors.get(id))
                        .map_or(0, |actor| actor.halt_mask)
                }),
                windows: statuses,
                resume_time: self.application.flags_176 & 0x20 != 0
                    && self.system_parameters.app_flags_177() & 2 == 0,
                pause_byte,
            };
            self.application.flags_176 &= !0x20;
            if owner == 0x15 {
                // The pause sets stick-as-D-pad.
                *self.stick_as_dpad_mut() = 1;
            }
            self.map.world_clock.enabled = false;
            self.map.animation.set_halt(8, 8);
            self.clock_environment.camera_halted = true;
            if owner == 0x15 {
                self.clock_environment.scripts_halted = true;
            }
            self.set_all_character_halts(8, 8);
            self.battle_window_message(8, 9)?;
            if owner == 4 {
                self.battle_window_message(0x15, 9)?;
                self.battle.presentation.analysis_pause = Some(saved);
            } else {
                self.battle.presentation.tactics_pause = Some(saved);
            }
        } else if let Some(saved) = if owner == 4 {
            self.battle.presentation.analysis_pause.take()
        } else {
            self.battle.presentation.tactics_pause.take()
        } {
            self.map.world_clock.enabled = saved.clock_enabled;
            self.map.animation.set_halt(saved.map_halt, 8);
            self.clock_environment.camera_halted = saved.camera_halted;
            if owner == 0x15 {
                self.clock_environment.scripts_halted = saved.scripts_halted;
            }
            self.restore_character_halts(saved.actor_halts, 8);
            if owner == 0x15 {
                // The resume restores it.
                *self.stick_as_dpad_mut() = saved.pause_byte;
            }
            if owner == 4 {
                self.application.flags_176 &= !0x20;
            }
            if saved.resume_time {
                self.application.flags_176 |= 0x20;
            }
            for (id, status) in saved.windows {
                if id == u32::from(owner) {
                    continue;
                }
                let show: i32 = if status & 1 != 0 { 3 } else { 4 };
                let stop: i32 = if status & 2 != 0 { 8 } else { 9 };
                if matches!(id, 4 | 8 | 0xe | 0x10 | 0x15 | 0x1b) {
                    self.battle_window_message(id as u16, show as u32)?;
                    self.battle_window_message(id as u16, stop as u32)?;
                } else {
                    if id == 25 {
                        self.obi_send(show);
                        self.obi_send(stop);
                    } else {
                        self.window_send(id, show, None);
                        self.window_send(id, stop, None);
                    }
                }
            }
        }
        Ok(())
    }

    fn battle_tactics_row(
        &self,
        identity: BattleId,
        previous: Option<TacticsCharacterRow>,
    ) -> io::Result<TacticsCharacterRow> {
        let character = u16::try_from(identity.number)
            .map_err(|_| invalid("battle window character exceeds native identity"))?;
        let instance = u16::try_from(identity.instance)
            .map_err(|_| invalid("battle window instance exceeds native identity"))?;
        let actor = self.battle.identity(identity);
        let live = actor.and_then(|id| self.battle.character(id));
        let hp = live.map_or(0, |c| c.hp);
        let hp_max = live.map_or_else(|| previous.map_or(0, |row| row.hp_max), |c| c.hp_max);
        let person = self
            .session_seed
            .as_ref()
            .and_then(|seed| seed.state.people.get(u32::from(character)));
        let mut name = person.map_or([0; 16], |person| {
            std::array::from_fn(|index| {
                u16::from_le_bytes([
                    person.prefix()[0x2c + index * 2],
                    person.prefix()[0x2d + index * 2],
                ])
            })
        });
        let face_variant = person.map_or(0, |person| person.armor_model());
        if let Some(parameters) = actor.and_then(|id| self.battle.parameters.get(&id)) {
            let source = parameters.life.get(0x2c..0x4c).ok_or_else(|| {
                invalid("battle window character name exceeds native parameter row")
            })?;
            name = std::array::from_fn(|index| {
                u16::from_le_bytes([source[2 * index], source[2 * index + 1]])
            });
        }
        Ok(TacticsCharacterRow {
            character,
            instance,
            actor,
            hp,
            // The party state update preserves the previous gauge value until
            // the next HP transition; unchanged Runs do not replace it.
            previous_hp: previous.map_or(hp, |row| {
                if row.hp == hp {
                    row.previous_hp
                } else {
                    row.hp
                }
            }),
            hp_max,
            ailment: live.map_or(0, |c| c.ailment),
            enabled: hp != 0,
            name,
            name_variant: live.map_or(0, |c| c.order.flags.enemy_variant()),
            face_variant,
        })
    }

    /// The facts FrameIn reads: the hero's number, the hit counter and the
    /// party rows. None of them need the script owner.
    fn battle_tactics_frame_in_facts(
        &self,
        previous: &[TacticsCharacterRow],
    ) -> io::Result<TacticsWindowFacts> {
        let seed = self
            .session_seed
            .as_ref()
            .ok_or_else(|| invalid("battle window requires persistent config and people"))?;
        let mut facts = TacticsWindowFacts::default();
        let runtime = self.battle.runtime.as_ref();
        facts.hero_character = seed.state.config.current_character();
        if let Some(counter_hero) = self.battle.characters.iter().find(|c| c.controlled_hero) {
            facts.hit_count = counter_hero
                .target
                .and_then(|id| self.battle.character(id))
                .map_or(0, |target| target.action.damage_chain as i32);
            facts.hit_counter_eligible = runtime.is_some_and(|runtime| {
                counter_hero.action.damage_to_target_time == runtime.elapsed()
            });
        }
        let mut party = Vec::new();
        if !previous.is_empty() {
            for old in previous {
                party.push(self.battle_tactics_row(
                    BattleId {
                        number: u32::from(old.character),
                        instance: u32::from(old.instance),
                    },
                    Some(*old),
                )?);
            }
        } else if let Some(runtime) = runtime {
            for number in seed
                .state
                .config
                .party()
                .into_iter()
                .take(4)
                .filter(|number| *number != 0)
            {
                for order in
                    runtime.setup().orders().iter().filter(|order| {
                        order.flags.team() == 0 && order.character == u32::from(number)
                    })
                {
                    let identity = BattleId::from(*order);
                    let old = previous.iter().copied().find(|row| {
                        u32::from(row.character) == identity.number
                            && u32::from(row.instance) == identity.instance
                    });
                    party.push(self.battle_tactics_row(identity, old)?);
                }
            }
        }
        if party.len() > 4 {
            return Err(invalid("battle window native party exceeds four rows"));
        }
        for (slot, row) in party.into_iter().enumerate() {
            facts.party[slot] = Some(row);
        }
        Ok(facts)
    }

    /// Whether the battle window may pause for its lists: no link up, no
    /// camp or Volty break running, no analysis, and the hero standing.
    pub(super) fn battle_tactics_can_pause(
        &self,
        hero: Option<&crate::combat::character::BattleCharacter>,
        active_formation: i32,
    ) -> bool {
        let phase = self.battle.runtime.as_ref().map(|runtime| runtime.phase());
        let halting = matches!(
            phase,
            Some(
                BattlePhase::CampStart
                    | BattlePhase::CampLoop
                    | BattlePhase::CampEnd
                    | BattlePhase::VoltyBreakStart
                    | BattlePhase::VoltyBreakLoop
                    | BattlePhase::VoltyBreakEnd
            )
        ) || self.battle_formation_pause_running();
        active_formation == 0
            && !halting
            && self.battle.presentation.analysis_result == -1
            && hero.is_some_and(|c| matches!(c.action.public_status(), 0..=2))
    }

    fn battle_tactics_facts(
        &self,
        interpreter: &Interpreter,
        previous: &[TacticsCharacterRow],
    ) -> io::Result<TacticsWindowFacts> {
        let tables = self.battle_effect_tables()?;
        let seed = self
            .session_seed
            .as_ref()
            .ok_or_else(|| invalid("battle window requires persistent config and people"))?;
        let mut facts = self.battle_tactics_frame_in_facts(previous)?;
        let runtime = self.battle.runtime.as_ref();
        facts.quit = runtime.is_none_or(|runtime| runtime.phase() != BattlePhase::BattleLoop);
        let heroes: Vec<_> = self
            .battle
            .characters
            .iter()
            .filter(|c| c.controlled_hero && c.live())
            .collect();
        let hero = heroes.first().copied();
        facts.hero = hero.map(|c| c.actor);
        facts.hero_live = hero.is_some();
        facts.hero_leader = hero.is_some_and(|c| c.leader);
        facts.analysis_result = self.battle.presentation.analysis_result;
        facts.active_formation = hero
            .and_then(|c| self.battle.formations.manager(c.actor))
            .map_or(0, |manager| manager.id);
        facts.can_pause = self.battle_tactics_can_pause(hero, facts.active_formation);
        // The window's can-use check asks the ailment controller alone, before use.
        facts.can_item = hero.is_some_and(|c| ailment_can_item(c.ailment));
        facts.can_tactics = hero.is_some_and(|c| {
            c.action.tactic.is_none()
                && !c.action.sequencer_running
                && !c.action.tactics_failure(c.ailment)
                && !self
                    .battle
                    .characters
                    .iter()
                    .any(|other| other.actor != c.actor && other.action.tactic.is_some())
        });
        facts.order_list = facts.hero_leader && interpreter.flags.get(0x13f);
        facts.item_restriction =
            u8::from(interpreter.flags.get(0x1b9)) | (u8::from(interpreter.flags.get(0x1ba)) << 1);
        facts.formation_restriction =
            u8::from(interpreter.flags.get(0x1bb)) | (u8::from(interpreter.flags.get(0x1bc)) << 1);
        facts.learned_formations =
            std::array::from_fn(|id| id == 0 || interpreter.flags.get(0x6a3 + id as u32));
        for (id, can) in facts.can_formations.iter_mut().take(11).enumerate() {
            *can = match hero {
                Some(c) => self.battle_can_formation(id as i32, c.actor)?,
                None => false,
            };
        }
        facts.shortcuts = std::array::from_fn(|slot| {
            let id = (0..8).fold(0i32, |id, bit| {
                id | ((i32::from(interpreter.flags.get(0x6b3 + slot as u32 * 8 + bit))) << bit)
            });
            if id == 0 { -1 } else { id }
        });
        let tactics = BattleSetFile::parse(
            &tables.tactics,
            BattleSetKind::Tactics,
            ApcLimits::default(),
        )?;
        for id in 0..50 {
            facts.tactics[id] = tactics.tactics_metadata(id as u16).copied();
            facts.unlocked_tactics[id] = interpreter.flags.get(0x3b6 + id as u32);
            facts.affordable_tactics[id] = facts.tactics[id].is_some_and(|metadata| {
                heroes.len() == 1 && facts.can_tactics && heroes[0].volty.value >= metadata.cost
            });
        }
        facts.hero_target = hero
            .and_then(|hero| hero.target)
            .and_then(|id| self.battle.character(id))
            .map(|c| self.battle_tactics_row(BattleId::from(c.order), None))
            .transpose()?;
        let items = ItemParameters::parse(&tables.item_parameters, 1024)?;
        let person = seed
            .state
            .people
            .get(u32::from(facts.hero_character))
            .ok_or_else(|| invalid("battle window hero inventory absent"))?;
        for entry in person.inventory.entries() {
            let row = items.record(u32::from(entry.item()))?;
            if row.kind() == 7 && row.bytes()[0x15] & 4 != 0 {
                facts.items.push(TacticsItemRow {
                    number: entry.item(),
                    count: entry.quantity(),
                    flags: entry.flags(),
                    use_style: (row.bytes()[0x15] >> 3) & 7,
                    special_effect: row.special_effect() & 0xfff,
                });
            }
        }
        facts.last_item = interpreter.values.global[88] as u16;
        facts.restricted_item = interpreter.values.global[68];
        Ok(facts)
    }

    pub(crate) fn run_battle_tactics_window(
        &mut self,
        assets: &mut dyn EventAssets,
        pad: crate::pad::Ps2PadState,
        sync: f32,
        interpreter: &mut Interpreter,
    ) -> io::Result<()> {
        self.run_battle_analysis_window(assets, pad, sync, Some(&mut *interpreter))?;
        // A waiting FrameIn or FrameOut is retried before a stopped window
        // returns.
        self.take_battle_tactics_frame_in(sync)?;
        self.retry_battle_tactics_frame_out()?;
        let Some(mut manager) = self.battle.presentation.tactics.take() else {
            return Ok(());
        };
        let result = (|| {
            if manager.stopped {
                return Ok(());
            }
            match manager.stage {
                // Init closes the result; the rest of its state is the
                // manager's starting state.
                WindowStage::Init => {
                    manager.result = -1;
                    manager.stage = WindowStage::Loading;
                    return Ok(());
                }
                WindowStage::Loading => {
                    if self.battle_window_data_ready() {
                        manager.stage = WindowStage::Loaded;
                    }
                    return Ok(());
                }
                WindowStage::Loaded => {}
            }
            if self.battle.tables.is_none() {
                return Ok(());
            }
            let previous = manager.party_rows();
            let facts = self.battle_tactics_facts(interpreter, &previous)?;
            let own_status = u8::from(manager.shown) | (u8::from(manager.stopped) << 1);
            let mut host = TacticsBridge {
                world: self,
                assets,
                interpreter,
                own_status,
            };
            let (_, repeated) = host.world.messages.windows.current_save_load_pad();
            manager.run(&facts, pad.pressed, repeated, sync, &mut host)
        })();
        self.battle.presentation.tactics_result = manager.result;
        self.battle.presentation.tactics = Some(manager);
        result
    }
    pub(crate) fn battle_tactics_ok(
        &mut self,
        _assets: &mut dyn EventAssets,
        actor: ActorId,
    ) -> io::Result<()> {
        let identity = self.battle.character(actor).map(|character| {
            (
                character.order.character as u16,
                character.order.instance as u16,
            )
        });
        if let Some((character, instance)) = identity
            && let Some(manager) = self.battle.presentation.tactics.as_mut()
        {
            manager.tactics_ok(character, instance);
        }
        Ok(())
    }
    pub fn battle_tactics_frames(&self) -> Vec<BattlePrimitiveFrame> {
        let mut frames = self
            .battle
            .presentation
            .tactics
            .as_ref()
            .map_or_else(Vec::new, TacticsWindowManager::primitive_frames);
        if let Some(analysis) = &self.battle.presentation.analysis {
            frames.extend(analysis.primitive_frames());
        }
        frames
    }
    pub fn battle_tactics_menu_frames(&self) -> Vec<TacticsMenuFrame> {
        let mut frames = self
            .battle
            .presentation
            .tactics
            .as_ref()
            .filter(|manager| manager.shown)
            .map_or_else(Vec::new, TacticsWindowManager::menu_frames);
        if let Some(analysis) = &self.battle.presentation.analysis {
            frames.extend(analysis.menu_frames());
        }
        frames
    }
}

#[cfg(test)]
#[path = "../../tests/unit/world/battle_tactics.rs"]
mod tests;
