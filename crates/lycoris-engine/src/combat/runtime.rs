//! Scene/battle lifecycle with explicit host actions.
//!
//! Every wait is driven by state the host reports; the host must never treat
//! missing data as ready.

use super::finish::{
    FieldClassEvidence, FinishCharacter, FinishCheck, FinishEffect, FinishFrame, HeroActionEvidence,
};
use super::setup::{AddOrderResult, BattleOrder, BattleSettings, BattleSetup};
use std::io;

#[derive(
    Debug,
    Clone,
    Copy,
    Default,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    serde::Serialize,
    serde::Deserialize,
)]
#[serde(default)]
pub struct BattleId {
    pub number: u32,
    pub instance: u32,
}

impl From<BattleOrder> for BattleId {
    fn from(order: BattleOrder) -> Self {
        Self {
            number: order.character,
            instance: order.instance,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[repr(u8)]
pub enum BattlePhase {
    EntryBegin,
    EntryCloseTalk,
    EntryFadeAndSave,
    EntryLoadOverlay,
    EntryLoadPacking,
    EntryDeleteCharacters,
    EntryReleaseHold,
    TaskStart,
    Start,
    LoadMapStart,
    LoadMapWait,
    ChangeMapWait,
    LoadPartyStart,
    LoadPartyWait,
    AttachPartyStart,
    AttachPartyWait,
    ProvisionalStart,
    LoadEtcStart,
    LoadEtcWait,
    AttachEtcStart,
    AttachEtcWait,
    BattleStart,
    BattleLoop,
    CampStart,
    CampLoop,
    CampEnd,
    VoltyBreakStart,
    VoltyBreakLoop,
    VoltyBreakEnd,
    BattlePreEnd,
    BattlePreEndWait,
    BattleEnd,
    End,
    ReturnBegin,
    ReturnWait,
    ReturnDeleteCharacters,
    ReturnReleaseHold,
    ReturnFieldStart,
    Finished,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum SaveEnvironment {
    /// Scene mode transition: time, map animation, camera halt, ambient, character halt.
    Scene,
    /// Character halt (8,8), used by camp and Volty Break.
    BattleCharacters,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum AppFlagByte {
    Flags174,
    Flags176,
    Flags177,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum WindowParameter {
    None,
    /// The readiness query passes the mutable two-byte {1,0} structure.
    ReadyQuery,
}

/// The battle load order: four independently interpreted u16 values, not a file list.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct CharacterLoadOrder {
    pub character: u16,
    pub model: u16,
    pub animation: u16,
    pub action: u16,
}

/// Concrete operations, applied in order by the World/application adapter.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub enum BattleEffect {
    ConfigFlag {
        number: u32,
        value: bool,
    },
    AppFlags {
        byte: AppFlagByte,
        clear: u8,
        set: u8,
    },
    PartyFlag {
        byte: u16,
        clear: u8,
        set: u8,
    },
    ScriptTransitionHalt(bool),
    PushEnvironment(SaveEnvironment),
    PopEnvironment(SaveEnvironment),
    Window {
        number: u16,
        message: u32,
        parameter: WindowParameter,
    },
    ReleaseTalkBustups,
    FadeOutAllSe,
    BattleInFade {
        kind: u32,
        value: f32,
    },
    PauseBgm {
        slot: u32,
        frames: u32,
    },
    PlaySe {
        bank: u32,
        number: u32,
    },
    BattleBgm {
        number: u16,
    },
    ColorFade {
        from: u32,
        to: u32,
        frames: f32,
        slot: u32,
        flags: u32,
    },
    StopFade(u32),
    DeleteBackgroundData(u32),
    SaveFieldState,
    SetTask {
        number: u32,
        flags: u32,
    },
    ReleaseTask(u32),
    RunTask {
        number: u32,
        flags: u32,
    },
    PublishTaskStarted(u32),
    SettingsLocked(bool),
    StoreBattleMap(u16),
    LoadMap {
        map: u16,
        mode: u32,
        preload: bool,
    },
    SettingMap(u32),
    ChangeMap {
        slot: u8,
        map: u16,
        flags: u32,
    },
    FieldPersonMapInOut {
        mode: u32,
        sub_mode: u32,
    },
    LoadPacking {
        slot: u8,
        number: u16,
    },
    ReleasePacking(u8),
    /// Reply must be Integer(the current delete-all-characters return).
    DeleteAllCharacters(i32),
    DeleteCharacter(BattleId),
    LoadCharacterFiles {
        orders: Vec<CharacterLoadOrder>,
    },
    LoadScriptFile(u16),
    DeleteScriptFile(i32),
    BackgroundCameraByte {
        offset: u16,
        value: u8,
    },
    BackgroundFlags {
        clear: u16,
        set: u16,
    },
    SetBackgroundDisplay {
        selector: u32,
        value: u32,
    },
    HideLandscapeGroup {
        kind: u32,
        count: u32,
        header_set: u16,
        object_set: u32,
    },
    /// Reply must be Boolean(success). Field/action owners initialize actual plugins.
    MakeCharacter(BattleOrder),
    SetCharacterAttached {
        character: BattleId,
        value: bool,
    },
    /// Reply must be Boolean(success); failed activation deletes that battle character.
    ActivatePlugin {
        character: BattleId,
        number: u16,
        /// The AI activation argument is 1 during loading and 0 at battle start.
        mode: u32,
    },
    SetLeader(BattleId),
    /// Reply must be Integer(the active loader animation type).
    ReadAnimationType(BattleId),
    AttachCharacter(BattleId),
    /// Capture the flag after the negation roll, before host callbacks.
    AttachCharacterSecond {
        character: BattleId,
        ambush: bool,
    },
    /// Reply must be Boolean(the unsigned Random(100) < summed revision roll).
    RollAmbushNegation,
    SetScriptSubject {
        mode: i32,
        script: i32,
        subject: Option<BattleId>,
    },
    CreateBattleManagers,
    DeleteBattleManagers,
    CreateTargetCursors,
    ShowTargetCursors(bool),
    /// Command cursor, then attack cursor; each executes its own state handler.
    RunTargetCursors,
    LoadBattleVoice {
        character: BattleId,
        slot: u8,
    },
    LoadTechniqueData,
    LoadOtherData(u32),
    ReleaseOtherData(u32),
    ReleaseCharacterParameters(u32),
    LoadTexture {
        bank: u32,
        number: u32,
        slot: u32,
        mask: u16,
        mode: bool,
    },
    LoadPaf {
        slot: u32,
        member: i32,
    },
    ReleaseTexture(u32),
    ReleasePaf(u32),
    ReleaseDataCenterFile(u16),
    LoadFaceIcons,
    LoadTalk {
        slot: u32,
        kind: u32,
    },
    ReleaseTalk(u32),
    ReleaseTalkIfKind {
        slot: u32,
        kind: u32,
    },
    MakeTacticsAttackParameters,
    MakeItemAttackParameters,
    SetFinishHeld(bool),
    Finish(FinishEffect),
    StoreFinishWord(u16),
    AttachAttackParameters(BattleId),
    InitializeAcquisition,
    ClearEquipmentPreload,
    RunConversation,
    RunScreenFlash,
    ChangeGameMode(u8),
    DeleteTactics(BattleId),
    StopStartingTactics(BattleId),
    EndFormation(BattleId),
    ClearAilment {
        character: BattleId,
        neglect: bool,
    },
    EndSuck(BattleId),
    AbortFinishSpecialEffects(BattleId),
    StopRotate(BattleId),
    DisablePluginActivation(BattleId),
    SetConversationEnding(bool),
    LoadBattleSubMotion(BattleId),
    /// Reply must be Boolean(the current acquisition settlement's return).
    LiquidateAcquisition {
        result: u16,
    },
    /// Boolean(true) only when starting the script returns a nonnegative slot.
    StartVoltyScript {
        user: BattleId,
        script: i32,
    },
    ClearVoltyScriptFlag4 {
        user: BattleId,
        script: i32,
    },
    InvestigatorFlag {
        character: BattleId,
        bit: u8,
    },
    AddVolty {
        character: BattleId,
        amount: f32,
    },
    DetachCharacterData {
        character: BattleId,
        flags: u32,
    },
    ClearParticles(BattleId),
    SetStandPosition {
        character: BattleId,
        number: i32,
    },
    HideFieldClass(u32),
    CureEffect(BattleId),
    /// Host falls back to a forced idle (1) and a fall clear if the pose fails.
    Pose {
        character: BattleId,
        pose: u8,
    },
    DeleteConversationRequests,
    BattleWinMessage(Option<BattleId>),
    RevivePersistentKnockedOutPersons,
    StopScripts {
        number: i32,
        mode: i32,
    },
    ReleaseEndlessData,
    InitializeCharacterAlgorithms,
    ClearBackgroundCameraFlags,
    StopWindowsForTask(u32),
    SelectCamera {
        kind: u32,
        number: u32,
        flags: u32,
    },
    DeleteBackgroundCameras,
    SetGameModeTag(u16),
    ClearFieldPlacementLifeFlag(i16),
    ClearInitiatingPlacementLifeFlag,
    /// Starts field step 0 from live persistent state; not Preview reconstruction.
    StartFieldFromBattle {
        map: u16,
        event: super::setup::BattleEvent,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum BattleReply {
    Done,
    Boolean(bool),
    Integer(i32),
    /// The readiness reply's bit2 is returned separately from ordinary window messages.
    WindowBusy(bool),
}

#[derive(Debug, Clone, Copy, Default, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct EntryEvidence {
    pub current_map: u16,
    pub fallback_map: u16,
    pub secondary_map: Option<u16>,
    pub field_running: bool,
    pub field_return_map: u16,
    /// The party's talk-window status: the scene waits while this signed status is >0.
    pub talk_window_status: i32,
    pub task4_readiness: u8,
    pub battle_fade_at_hold: bool,
    pub packing_busy: bool,
}

#[derive(Debug, Clone, Copy, Default, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct LoadingEvidence {
    pub packing_busy: bool,
    pub script_file_busy: bool,
    pub loading_slots: u8,
    pub background_busy: bool,
    /// Script slot search (0,0,3,0,-1): map initializer 0 only.
    pub type3_script_live: bool,
    pub sound_busy: bool,
    /// Loading-check masks; set bits identify currently busy source groups.
    pub trigger_busy: u32,
    pub technique_loaded: bool,
    pub other_data2_loaded: bool,
    pub cursors_running: bool,
}

#[derive(Debug, Clone, Copy, Default, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct ScriptFlags {
    pub intro_low: bool,     // 0x213
    pub intro_high: bool,    // 0x214
    pub cleanup: bool,       // 0xDA
    pub pose: bool,          // 0xDB
    pub preload_field: bool, // 0x11A8
    pub charge_volty: bool,  // 0x1299
}

#[derive(Debug, Clone, Copy, Default, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct PartySlotEvidence {
    pub number: u16,
    pub used: bool,
}

#[derive(Debug, Clone, Copy, Default, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct LifecycleCharacter {
    pub id: BattleId,
    pub team: u8,
    pub role: u8,
    pub effect: bool,
    pub hero: bool,
    pub attached: bool,
    /// Battle order flags bit 21; the inverted sieve excludes these orders.
    pub order_not_attached: bool,
    pub attach_status: u8,
    pub live: bool,
    pub controlled: bool,
    pub ailment: u8,
    pub ailment_cured_by_event: bool,
    pub cure_on_finish_effect: bool,
    pub rebirth_wait: bool,
    pub has_comthink_control: bool,
    pub action_can_volty: bool,
    pub volty_percent: f32,
    pub ailment_can_attack: bool,
    pub formation_member: bool,
    pub target: Option<BattleId>,
    pub volty_script: Option<i32>,
    pub save_volty_revision: i16,
}

#[derive(Debug, Clone, Default, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct FinishEvidence {
    pub characters: Vec<FinishCharacter>,
    pub field_classes: Vec<FieldClassEvidence>,
    pub hero_action: Option<HeroActionEvidence>,
}

#[derive(Debug, Clone, Copy, Default, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct EndEvidence {
    pub battle_script_live: bool,
    pub volty_script_live: bool,
    pub event_return_enabled: bool,
    pub field_task_readiness: u8,
    pub field_fade_complete: bool,
    /// Whether any fade is working, including capture fades.
    pub any_fade_working: bool,
    pub field_initialized: bool,
    /// The battle-settings lock bit, read again at the field step-0 tail.
    pub battle_settings_locked: bool,
}

/// Owned observation lets the host execute effectful predicates without
/// retaining borrowed World state across their mutation boundary.
#[derive(Debug, Clone, Default, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct BattleEvidence {
    pub paused: bool,
    pub tactics_window_doing: bool,
    pub formation_pause_running: bool,
    pub entry: Option<EntryEvidence>,
    pub loading: Option<LoadingEvidence>,
    pub script_flags: Option<ScriptFlags>,
    pub characters: Option<Vec<LifecycleCharacter>>,
    pub finish: Option<FinishEvidence>,
    pub controlled_character: Option<BattleId>,
    pub party: Option<[PartySlotEvidence; 5]>,
    pub world_clock: Option<u32>,
    pub scene_mode: Option<u32>,
    pub end: Option<EndEvidence>,
}

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct RuntimeStep {
    pub before: BattlePhase,
    pub after: BattlePhase,
    pub effects: Vec<BattleEffect>,
    pub result_word: u16,
}

/// Each run belongs to the existing Session transaction. observe is read-only;
/// execute returns the CURRENT operation result, including effectful character
/// deletion, acquisition, plugin and window calls. An error must roll back the
/// outer host transaction; run_host commits its staged runtime only on success.
pub trait BattleLifecycleHost {
    fn observe(&self, phase: BattlePhase) -> io::Result<BattleEvidence>;
    fn execute(&mut self, effect: &BattleEffect) -> io::Result<BattleReply>;
    /// Shared managers run after the state handler and observe its current
    /// state and elapsed time, including a transition made in this same Run.
    fn publish_state(&mut self, _phase: BattlePhase, _elapsed: f32) {}
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct PendingVolty {
    pub user: BattleId,
    pub script: Option<i32>,
}

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct BattleRuntime {
    setup: BattleSetup,
    phase: BattlePhase,
    quiet: bool,
    map_mode: u8,
    loaded_map: u16,
    return_map: u16,
    elapsed: f32,
    finish: Option<FinishCheck>,
    result_word: u16,
    scene_environment: bool,
    character_environment: bool,
    pending_volty: Option<PendingVolty>,
    killer: Option<BattleId>,
    field_preload_countdown: u8,
    teardown_step: u8,
    release_requested: bool,
}

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct TaskEndStep {
    pub complete: bool,
    pub effects: Vec<BattleEffect>,
}

impl BattlePhase {
    /// The scene's run at task level 2, before the scene steps and characters.
    pub const fn is_scene_transition(self) -> bool {
        matches!(
            self,
            Self::EntryBegin
                | Self::EntryCloseTalk
                | Self::EntryFadeAndSave
                | Self::EntryLoadOverlay
                | Self::EntryLoadPacking
                | Self::EntryDeleteCharacters
                | Self::EntryReleaseHold
                | Self::ReturnBegin
                | Self::ReturnWait
                | Self::ReturnDeleteCharacters
                | Self::ReturnReleaseHold
                | Self::ReturnFieldStart
        )
    }

    /// The battle main run at task level 3, after the after-scene shared resources.
    pub const fn is_main_state(self) -> bool {
        !self.is_scene_transition() && !matches!(self, Self::TaskStart | Self::Finished)
    }

    /// Whether task 4 is in a battle setup state, from the start state through the
    /// battle-start state. An ailment created in one of them starts silently.
    pub const fn is_battle_setup_state(self) -> bool {
        matches!(
            self,
            Self::Start
                | Self::LoadMapStart
                | Self::LoadMapWait
                | Self::ChangeMapWait
                | Self::LoadPartyStart
                | Self::LoadPartyWait
                | Self::AttachPartyStart
                | Self::AttachPartyWait
                | Self::ProvisionalStart
                | Self::LoadEtcStart
                | Self::LoadEtcWait
                | Self::AttachEtcStart
                | Self::AttachEtcWait
                | Self::BattleStart
        )
    }
}

impl BattleRuntime {
    /// Called only after the game-mode change (2 or 6) check succeeds.
    pub fn new(setup: BattleSetup, quiet: bool) -> Self {
        Self {
            setup,
            phase: BattlePhase::EntryBegin,
            quiet,
            map_mode: 0,
            loaded_map: 0,
            return_map: 0,
            elapsed: 0.0,
            finish: None,
            result_word: 0,
            scene_environment: false,
            character_environment: false,
            pending_volty: None,
            killer: None,
            field_preload_countdown: 0,
            teardown_step: 0,
            release_requested: false,
        }
    }

    pub fn phase(&self) -> BattlePhase {
        self.phase
    }
    /// Unit fixtures can supply the post-attach finish owner without pretending
    /// that their deliberately absent source loader ran.
    #[cfg(test)]
    pub(crate) fn test_with_initialized_finish(setup: BattleSetup, hero_exists: bool) -> Self {
        let mut runtime = Self::new(setup, false);
        runtime.finish = Some(FinishCheck::new(runtime.setup.settings.finish, hero_exists));
        runtime.phase = BattlePhase::BattleLoop;
        runtime
    }
    /// Unit fixtures that only need task 4 to stand in one state.
    #[cfg(test)]
    pub(crate) fn test_at_phase(setup: BattleSetup, phase: BattlePhase) -> Self {
        let mut runtime = Self::new(setup, false);
        runtime.phase = phase;
        runtime
    }
    pub fn setup(&self) -> &BattleSetup {
        &self.setup
    }
    pub fn settings(&self) -> &BattleSettings {
        &self.setup.settings
    }
    pub fn elapsed(&self) -> f32 {
        self.elapsed
    }
    pub fn result_word(&self) -> u16 {
        self.result_word
    }
    /// A direct write of the result halfword, as the debug menu's battle quick
    /// exit makes. The battle loop leaves on it at its next run, as it does when a
    /// finish term sets it.
    pub fn set_result_word(&mut self, word: u16) {
        self.result_word = word;
    }
    pub fn finish(&self) -> Option<&FinishCheck> {
        self.finish.as_ref()
    }
    pub fn pending_volty(&self) -> Option<&PendingVolty> {
        self.pending_volty.as_ref()
    }
    pub fn killer(&self) -> Option<BattleId> {
        self.killer
    }
    pub fn release_requested(&self) -> bool {
        self.release_requested
    }
    pub fn teardown_complete(&self) -> bool {
        self.teardown_step == 2
    }
    pub fn finished(&self) -> bool {
        self.phase == BattlePhase::Finished
    }

    /// EVD 0x16 remains effective for option bits/event while settings are locked.
    pub fn configure(&mut self, settings: BattleSettings) {
        self.setup.configure(settings);
    }
    /// The field-life flag is one word: the field's battle-return tail resets the
    /// World settings and this stored copy together.
    pub fn reset_field_life_flag(&mut self) {
        self.setup.settings.field_life_flag = -1;
    }
    pub fn add_order(&mut self, order: BattleOrder) -> AddOrderResult {
        self.setup.add(order)
    }

    /// Damage and sudden death supply this only at the team-0 enemy-KO call point.
    pub fn record_killer(&mut self, character: BattleId) {
        self.killer = Some(character);
    }
    pub fn character_deleted(&mut self, character: BattleId) {
        if self.killer == Some(character) {
            self.killer = None;
        }
    }

    pub fn is_halting(&self, include_pending: bool, evidence: &BattleEvidence) -> bool {
        matches!(
            self.phase,
            BattlePhase::CampStart
                | BattlePhase::CampLoop
                | BattlePhase::CampEnd
                | BattlePhase::VoltyBreakStart
                | BattlePhase::VoltyBreakLoop
                | BattlePhase::VoltyBreakEnd
        ) || (include_pending && self.pending_volty.is_some())
            || evidence.tactics_window_doing
            || evidence.formation_pause_running
    }

    pub fn retained_bytes(&self) -> usize {
        self.setup.retained_bytes() + self.finish.as_ref().map_or(0, FinishCheck::retained_bytes)
    }

    pub fn fold_digest(&self, mut fold: impl FnMut(u32)) {
        self.setup.fold_digest(&mut fold);
        fold(self.phase as u32);
        fold(u32::from(self.quiet));
        fold(u32::from(self.map_mode));
        fold(u32::from(self.loaded_map) | (u32::from(self.return_map) << 16));
        fold(self.elapsed.to_bits());
        fold(u32::from(self.finish.is_some()));
        if let Some(finish) = &self.finish {
            finish.fold_digest(&mut fold);
        }
        fold(u32::from(self.result_word));
        fold(u32::from(self.scene_environment));
        fold(u32::from(self.character_environment));
        fold(u32::from(self.pending_volty.is_some()));
        if let Some(pending) = &self.pending_volty {
            fold(pending.user.number);
            fold(pending.user.instance);
            fold(u32::from(pending.script.is_some()));
            if let Some(script) = pending.script {
                fold(script as u32);
            }
        }
        fold(u32::from(self.killer.is_some()));
        if let Some(killer) = self.killer {
            fold(killer.number);
            fold(killer.instance);
        }
        fold(u32::from(self.field_preload_countdown));
        fold(u32::from(self.teardown_step));
        fold(u32::from(self.release_requested));
    }

    /// Convenience dispatcher for deterministic harnesses. Session uses the two
    /// distinct task-stage methods below and task_start_host/task_end_host.
    pub fn run_host(
        &mut self,
        sync: f32,
        host: &mut impl BattleLifecycleHost,
    ) -> io::Result<RuntimeStep> {
        if self.phase == BattlePhase::TaskStart {
            return self.task_start_host(host);
        }
        if self.phase.is_scene_transition() {
            self.run_scene_host(host)
        } else {
            self.run_main_host(sync, host)
        }
    }

    pub fn run_scene_host(
        &mut self,
        host: &mut impl BattleLifecycleHost,
    ) -> io::Result<RuntimeStep> {
        // The Scene task handles an accepted authored Mode 1 independently of
        // the battle main. Script 8001/1 can request it while battle end and its
        // script are still live; waiting for the end state delays the field process.
        if self.phase.is_main_state() {
            let evidence = host.observe(self.phase)?;
            if qualified(evidence.scene_mode, "scene mode")? != 1 {
                return Ok(self.noop());
            }
            let mut candidate = self.clone();
            candidate.phase = BattlePhase::ReturnBegin;
            let mut step = self.noop();
            candidate.drive_scene(&evidence, host, &mut step.effects)?;
            step.after = candidate.phase;
            *self = candidate;
            return Ok(step);
        }
        if !self.phase.is_scene_transition() {
            return Ok(self.noop());
        }
        let evidence = host.observe(self.phase)?;
        let mut candidate = self.clone();
        let mut step = self.noop();
        candidate.drive_scene(&evidence, host, &mut step.effects)?;
        step.after = candidate.phase;
        step.result_word = candidate.result_word;
        *self = candidate;
        Ok(step)
    }

    pub fn run_main_host(
        &mut self,
        sync: f32,
        host: &mut impl BattleLifecycleHost,
    ) -> io::Result<RuntimeStep> {
        if !self.phase.is_main_state() {
            return Ok(self.noop());
        }
        if !sync.is_finite() || sync < 0.0 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "battle sync must be finite and nonnegative",
            ));
        }
        let evidence = host.observe(self.phase)?;
        if evidence.paused {
            return Ok(self.noop());
        }
        let mut candidate = self.clone();
        let mut step = self.noop();
        host.publish_state(candidate.phase, candidate.elapsed);
        emit(host, &mut step.effects, BattleEffect::RunTargetCursors)?;
        candidate.drive_main(sync, &evidence, host, &mut step.effects)?;
        host.publish_state(candidate.phase, candidate.elapsed);
        emit(host, &mut step.effects, BattleEffect::RunConversation)?;
        emit(host, &mut step.effects, BattleEffect::RunScreenFlash)?;
        step.after = candidate.phase;
        step.result_word = candidate.result_word;
        *self = candidate;
        Ok(step)
    }

    /// The task watcher invokes task start after creating the real task-4 owner.
    pub fn task_start_host(
        &mut self,
        host: &mut impl BattleLifecycleHost,
    ) -> io::Result<RuntimeStep> {
        if self.phase != BattlePhase::TaskStart {
            return Ok(self.noop());
        }
        let mut candidate = self.clone();
        let mut step = self.noop();
        emit(
            host,
            &mut step.effects,
            BattleEffect::AppFlags {
                byte: AppFlagByte::Flags176,
                clear: 0x61,
                set: 0x40,
            },
        )?;
        emit(
            host,
            &mut step.effects,
            BattleEffect::AppFlags {
                byte: AppFlagByte::Flags177,
                clear: 2,
                set: 0,
            },
        )?;
        candidate.setup.set_locked(true);
        emit(host, &mut step.effects, BattleEffect::SettingsLocked(true))?;
        for (number, value) in [(0x213, false), (0x214, false), (0xDC, true)] {
            flag(host, &mut step.effects, number, value)?;
        }
        emit(host, &mut step.effects, BattleEffect::SetGameModeTag(4))?;
        emit(host, &mut step.effects, BattleEffect::CreateBattleManagers)?;
        candidate.elapsed = 0.0;
        candidate.finish = None;
        candidate.result_word = 0;
        candidate.pending_volty = None;
        candidate.character_environment = false;
        candidate.killer = None;
        candidate.field_preload_countdown = 0;
        candidate.teardown_step = 0;
        candidate.release_requested = false;
        candidate.phase = BattlePhase::Start;
        emit(host, &mut step.effects, BattleEffect::PublishTaskStarted(4))?;
        step.after = candidate.phase;
        *self = candidate;
        Ok(step)
    }

    fn noop(&self) -> RuntimeStep {
        RuntimeStep {
            before: self.phase,
            after: self.phase,
            effects: Vec::new(),
            result_word: self.result_word,
        }
    }

    fn drive_scene(
        &mut self,
        evidence: &BattleEvidence,
        host: &mut impl BattleLifecycleHost,
        out: &mut Vec<BattleEffect>,
    ) -> io::Result<()> {
        use BattleEffect as E;
        use BattlePhase as P;
        match self.phase {
            P::EntryBegin => {
                flag(host, out, 0, true)?;
                emit(
                    host,
                    out,
                    E::AppFlags {
                        byte: AppFlagByte::Flags174,
                        clear: 0x0C,
                        set: 0,
                    },
                )?;
                emit(
                    host,
                    out,
                    E::AppFlags {
                        byte: AppFlagByte::Flags176,
                        clear: 0x20,
                        set: 0,
                    },
                )?;
                emit(host, out, E::PushEnvironment(SaveEnvironment::Scene))?;
                self.scene_environment = true;
                emit(host, out, E::ScriptTransitionHalt(true))?;
                // Generic GMCP initialization falls through into mode step 1.
                self.close_talk(host, out)?;
            }
            P::EntryCloseTalk => self.close_talk(host, out)?,
            P::EntryFadeAndSave => {
                window(host, out, 0x19, 5)?;
                let entry = qualified(evidence.entry, "battle entry gates")?;
                if entry.talk_window_status > 0 {
                    return Ok(());
                }
                emit(host, out, E::FadeOutAllSe)?;
                if !self.quiet {
                    emit(
                        host,
                        out,
                        E::BattleInFade {
                            kind: 0x10,
                            value: 0.0,
                        },
                    )?;
                    emit(
                        host,
                        out,
                        E::PauseBgm {
                            slot: 0,
                            frames: 10,
                        },
                    )?;
                    emit(
                        host,
                        out,
                        E::PlaySe {
                            bank: 0,
                            number: 0x63,
                        },
                    )?;
                }
                emit(host, out, E::DeleteBackgroundData(1))?;
                if entry.field_running {
                    emit(host, out, E::SaveFieldState)?;
                    // The live field's map is written to the config here. A
                    // previously saved entry map is not the battle's return map.
                    let saved = host.observe(self.phase)?;
                    self.return_map =
                        qualified(saved.entry, "saved battle return map")?.field_return_map;
                } else {
                    self.return_map = entry.field_return_map;
                }
                for number in 0..8 {
                    if number != 4 {
                        emit(host, out, E::ReleaseTask(number))?;
                    }
                }
                emit(
                    host,
                    out,
                    E::SetTask {
                        number: 4,
                        flags: 3,
                    },
                )?;
                emit(
                    host,
                    out,
                    E::AppFlags {
                        byte: AppFlagByte::Flags176,
                        clear: 0x10,
                        set: 0,
                    },
                )?;
                emit(
                    host,
                    out,
                    E::PartyFlag {
                        byte: 3,
                        clear: 0x10,
                        set: 0,
                    },
                )?;
                self.setup.set_locked(true);
                emit(host, out, E::SettingsLocked(true))?;
                self.phase = P::EntryLoadOverlay;
            }
            P::EntryLoadOverlay => {
                let entry = qualified(evidence.entry, "battle overlay gates")?;
                if entry.task4_readiness < 2 || (!self.quiet && !entry.battle_fade_at_hold) {
                    return Ok(());
                }
                emit(
                    host,
                    out,
                    E::BattleBgm {
                        number: self.setup.settings.bgm,
                    },
                )?;
                for slot in 0xA..=0xC {
                    emit(host, out, E::ReleaseTexture(slot))?;
                }
                emit(host, out, E::ReleasePaf(0xA))?;
                emit(host, out, E::ReleaseDataCenterFile(0xB8))?;
                emit(host, out, E::ReleaseOtherData(1))?;
                for kind in [3, 5, 6] {
                    emit(host, out, E::ReleaseCharacterParameters(kind))?;
                }
                emit(host, out, E::ReleaseTalk(1))?;
                emit(host, out, E::ReleaseTalk(2))?;
                emit(host, out, E::DeleteScriptFile(0))?;
                let (stored, load) = self
                    .setup
                    .settings
                    .resolve_map(entry.fallback_map, entry.current_map);
                self.setup.settings.map = stored;
                self.loaded_map = load;
                emit(host, out, E::StoreBattleMap(stored))?;
                if load != entry.current_map {
                    emit(
                        host,
                        out,
                        E::LoadMap {
                            map: load,
                            mode: 2,
                            preload: false,
                        },
                    )?;
                }
                emit(host, out, E::DeleteBackgroundData(0))?;
                for (number, value) in [
                    (0x10A, true),
                    (0x10B, false),
                    (0x10C, false),
                    (0x10D, true),
                    (0x10E, true),
                    (0x113, false),
                    (0x399, false),
                    (0x1258, false),
                ] {
                    flag(host, out, number, value)?;
                }
                self.phase = P::EntryLoadPacking;
            }
            P::EntryLoadPacking => {
                emit(
                    host,
                    out,
                    E::FieldPersonMapInOut {
                        mode: 2,
                        sub_mode: 0,
                    },
                )?;
                emit(
                    host,
                    out,
                    E::LoadPacking {
                        slot: 0,
                        number: 1000,
                    },
                )?;
                self.phase = P::EntryDeleteCharacters;
            }
            P::EntryDeleteCharacters => {
                if integer(
                    emit(host, out, E::DeleteAllCharacters(1))?,
                    "entry character deletion",
                )? == 0
                {
                    self.phase = P::EntryReleaseHold;
                }
            }
            P::EntryReleaseHold => {
                if qualified(evidence.entry, "battle packing gate")?.packing_busy {
                    return Ok(());
                }
                for message in [5, 1, 0xC, 0x3EC] {
                    window(host, out, 0x19, message)?;
                }
                flag(host, out, 0, false)?;
                emit(host, out, E::ScriptTransitionHalt(false))?;
                self.pop_scene(host, out)?;
                emit(
                    host,
                    out,
                    E::RunTask {
                        number: 4,
                        flags: 0,
                    },
                )?;
                self.phase = P::TaskStart;
            }
            P::ReturnBegin => {
                if !self.scene_environment {
                    emit(host, out, E::PushEnvironment(SaveEnvironment::Scene))?;
                    self.scene_environment = true;
                    emit(host, out, E::ScriptTransitionHalt(true))?;
                }
                flag(host, out, 0, true)?;
                if !qualified(evidence.end, "field return existing fade gate")?.any_fade_working {
                    // The colour fade's fourth argument 1 is its hold flag, not a slot.
                    emit(
                        host,
                        out,
                        E::ColorFade {
                            from: 0,
                            to: 0x8000_0000,
                            frames: 60.0,
                            slot: 0,
                            flags: 1,
                        },
                    )?;
                }
                for number in 0..8 {
                    emit(host, out, E::ReleaseTask(number))?;
                }
                self.release_requested = true;
                emit(
                    host,
                    out,
                    E::SetTask {
                        number: 2,
                        flags: 3,
                    },
                )?;
                self.phase = P::ReturnWait;
            }
            P::ReturnWait => {
                let end = qualified(evidence.end, "field return gates")?;
                if !end.field_fade_complete || end.field_task_readiness < 2 {
                    return Ok(());
                }
                emit(host, out, E::StopFade(1))?;
                emit(host, out, E::StopFade(2))?;
                self.phase = P::ReturnDeleteCharacters;
            }
            P::ReturnDeleteCharacters => {
                if integer(
                    emit(host, out, E::DeleteAllCharacters(1))?,
                    "field return deletion",
                )? != 0
                {
                    return Ok(());
                }
                emit(host, out, E::DeleteBackgroundData(0))?;
                emit(
                    host,
                    out,
                    E::SelectCamera {
                        kind: 0,
                        number: 0,
                        flags: 0,
                    },
                )?;
                emit(host, out, E::DeleteBackgroundCameras)?;
                self.phase = P::ReturnReleaseHold;
            }
            P::ReturnReleaseHold => {
                emit(host, out, E::ScriptTransitionHalt(false))?;
                self.pop_scene(host, out)?;
                emit(
                    host,
                    out,
                    E::RunTask {
                        number: 2,
                        flags: 0,
                    },
                )?;
                flag(host, out, 0, false)?;
                self.phase = P::ReturnFieldStart;
            }
            P::ReturnFieldStart => {
                let end = qualified(evidence.end, "live game start gate")?;
                if !end.field_initialized {
                    return Ok(());
                }
                // Field step 0 route 4 already ran the life-flag tail
                // and stored tag 3 in its own run.
                emit(
                    host,
                    out,
                    E::StartFieldFromBattle {
                        map: self.return_map,
                        event: self.setup.settings.event,
                    },
                )?;
                self.phase = P::Finished;
            }
            _ => {}
        }
        Ok(())
    }

    fn close_talk(
        &mut self,
        host: &mut impl BattleLifecycleHost,
        out: &mut Vec<BattleEffect>,
    ) -> io::Result<()> {
        for message in [5, 1, 0xC] {
            window(host, out, 0x19, message)?;
        }
        emit(host, out, BattleEffect::ReleaseTalkBustups)?;
        self.phase = BattlePhase::EntryFadeAndSave;
        Ok(())
    }

    fn drive_main(
        &mut self,
        sync: f32,
        evidence: &BattleEvidence,
        host: &mut impl BattleLifecycleHost,
        out: &mut Vec<BattleEffect>,
    ) -> io::Result<()> {
        use BattleEffect as E;
        use BattlePhase as P;
        match self.phase {
            P::Start => self.phase = P::LoadMapStart,
            P::LoadMapStart => {
                emit(host, out, E::DeleteAllCharacters(1))?; // The return is ignored.
                emit(
                    host,
                    out,
                    E::LoadScriptFile(self.setup.settings.script_file()),
                )?;
                let entry = qualified(evidence.entry, "battle map selection")?;
                let map = self.setup.settings.map;
                if map == entry.current_map {
                    self.map_mode = 0;
                } else {
                    self.map_mode = 2;
                    if entry.secondary_map != Some(map) {
                        emit(
                            host,
                            out,
                            E::LoadMap {
                                map,
                                mode: 2,
                                preload: false,
                            },
                        )?;
                    }
                }
                self.loaded_map = map;
                self.phase = P::LoadMapWait;
            }
            P::LoadMapWait => {
                let loading = qualified(evidence.loading, "battle map load gates")?;
                if loading.packing_busy
                    || loading.script_file_busy
                    || loading.loading_slots & (1 << self.map_mode) != 0
                {
                    return Ok(());
                }
                emit(
                    host,
                    out,
                    E::LoadCharacterFiles {
                        orders: common_character_loads(),
                    },
                )?;
                emit(host, out, E::ReleaseDataCenterFile(0x1D8))?;
                let mut slot = 4;
                for order in self
                    .setup
                    .orders()
                    .iter()
                    .filter(|order| order.flags.team() == 0 && order.character < 0x131)
                    .take(4)
                {
                    emit(
                        host,
                        out,
                        E::LoadPacking {
                            slot,
                            number: order.character as u16 + 1000,
                        },
                    )?;
                    slot += 1;
                }
                for slot in slot..8 {
                    emit(host, out, E::ReleasePacking(slot))?;
                }
                if self.map_mode == 0 {
                    emit(host, out, E::SettingMap(2))?;
                } else {
                    emit(
                        host,
                        out,
                        E::ChangeMap {
                            slot: self.map_mode,
                            map: self.loaded_map,
                            flags: 0x21,
                        },
                    )?;
                }
                emit(
                    host,
                    out,
                    E::BackgroundCameraByte {
                        offset: 1,
                        value: 0,
                    },
                )?;
                self.phase = P::ChangeMapWait;
            }
            P::ChangeMapWait => {
                let loading = qualified(evidence.loading, "battle map-change gates")?;
                if loading.background_busy || loading.type3_script_live {
                    return Ok(());
                }
                emit(
                    host,
                    out,
                    E::SetBackgroundDisplay {
                        selector: 0,
                        value: 0,
                    },
                )?;
                for kind in [1, 3] {
                    emit(
                        host,
                        out,
                        E::HideLandscapeGroup {
                            kind,
                            count: 99,
                            header_set: 0x8000,
                            object_set: 0x40,
                        },
                    )?;
                }
                emit(host, out, E::BackgroundFlags { clear: 0, set: 2 })?;
                self.phase = P::LoadPartyStart;
            }
            P::LoadPartyStart => {
                if qualified(evidence.loading, "battle party packing gate")?.packing_busy {
                    return Ok(());
                }
                for order in self.setup.orders().iter().copied() {
                    let id = BattleId::from(order);
                    if !boolean(
                        emit(host, out, E::MakeCharacter(order))?,
                        "battle character creation",
                    )? {
                        continue;
                    }
                    emit(
                        host,
                        out,
                        E::SetCharacterAttached {
                            character: id,
                            value: true,
                        },
                    )?;
                    for number in [0x301, 0x401, 0x601] {
                        if !activate(host, out, id, number)? {
                            break;
                        }
                    }
                }
                // The sieve sees successful creations in the CURRENT call.
                let current = host.observe(self.phase)?;
                self.fix_leaders(&current, host, out)?;
                let current = host.observe(self.phase)?;
                let characters = qualified(current.characters.as_deref(), "created battle roster")?;
                for character in characters.iter().filter(|character| character.team == 0) {
                    if !activate(host, out, character.id, 0x201)? {
                        continue;
                    }
                    let controlled = current
                        .controlled_character
                        .is_some_and(|id| id.number == character.id.number)
                        && character.id.instance as u8 == 0;
                    if !controlled && !activate(host, out, character.id, 0x102)? {
                        continue;
                    }
                    let animation = integer(
                        emit(host, out, E::ReadAnimationType(character.id))?,
                        "battle loader animation type",
                    )?;
                    activate(
                        host,
                        out,
                        character.id,
                        if matches!(animation, 3 | 5) {
                            0x502
                        } else {
                            0x501
                        },
                    )?;
                }
                self.phase = P::LoadPartyWait;
            }
            P::LoadPartyWait => {
                let loading = qualified(evidence.loading, "party loading triggers")?;
                let characters =
                    qualified(evidence.characters.as_deref(), "party attach statuses")?;
                if loading.trigger_busy & 0x8000 != 0
                    || characters
                        .iter()
                        .any(|c| c.team == 0 && c.attach_status < 2)
                {
                    return Ok(());
                }
                self.phase = P::AttachPartyStart;
            }
            P::AttachPartyStart => {
                for slot in 4..8 {
                    emit(host, out, E::ReleasePacking(slot))?;
                }
                let characters = qualified(evidence.characters.as_deref(), "party attach roster")?;
                for character in characters
                    .iter()
                    .filter(|c| c.team == 0 && !c.order_not_attached)
                {
                    emit(host, out, E::AttachCharacter(character.id))?;
                }
                if self.setup.settings.flags & 1 != 0
                    && boolean(
                        emit(host, out, E::RollAmbushNegation)?,
                        "native ambush-negation roll",
                    )?
                {
                    self.setup.settings.flags &= !1;
                }
                for character in characters
                    .iter()
                    .filter(|c| c.team == 0 && !c.order_not_attached)
                {
                    emit(
                        host,
                        out,
                        E::AttachCharacterSecond {
                            character: character.id,
                            ambush: self.setup.settings.flags & 1 != 0,
                        },
                    )?;
                }
                self.phase = P::AttachPartyWait;
            }
            P::AttachPartyWait => {
                let characters =
                    qualified(evidence.characters.as_deref(), "party running statuses")?;
                if characters
                    .iter()
                    .any(|c| c.team == 0 && c.attach_status == 3)
                {
                    return Ok(());
                }
                self.phase = P::ProvisionalStart;
            }
            P::ProvisionalStart => {
                emit(
                    host,
                    out,
                    E::AppFlags {
                        byte: AppFlagByte::Flags176,
                        clear: 0,
                        set: 0x20,
                    },
                )?;
                for (index, number) in self.setup.settings.packing.into_iter().enumerate() {
                    let slot = 2 + index as u8;
                    if number == 0 {
                        emit(host, out, E::ReleasePacking(slot))?;
                    } else {
                        emit(host, out, E::LoadPacking { slot, number })?;
                    }
                }
                let characters = qualified(evidence.characters.as_deref(), "battle intro subject")?;
                let subject = hero(characters).or_else(|| {
                    characters
                        .iter()
                        .find(|c| c.team == 0 && c.role != 0)
                        .map(|c| c.id)
                });
                emit(
                    host,
                    out,
                    E::SetScriptSubject {
                        mode: 1,
                        script: 1,
                        subject,
                    },
                )?;
                flag(host, out, 0x213, true)?;
                flag(host, out, 0x214, false)?;
                self.phase = P::LoadEtcStart;
            }
            P::LoadEtcStart => {
                let loading = qualified(evidence.loading, "battle auxiliary load gates")?;
                if loading.packing_busy || loading.sound_busy {
                    return Ok(());
                }
                let characters =
                    qualified(evidence.characters.as_deref(), "battle auxiliary roster")?;
                for character in characters.iter().filter(|c| c.team != 0) {
                    if !activate(host, out, character.id, 0x201)?
                        || !activate(host, out, character.id, 0x102)?
                    {
                        continue;
                    }
                    let animation = integer(
                        emit(host, out, E::ReadAnimationType(character.id))?,
                        "enemy loader animation type",
                    )?;
                    activate(
                        host,
                        out,
                        character.id,
                        if matches!(animation, 3 | 5) {
                            0x502
                        } else {
                            0x501
                        },
                    )?;
                }
                let current = host.observe(self.phase)?;
                let characters = qualified(current.characters.as_deref(), "battle voice roster")?;
                for (slot, character) in characters
                    .iter()
                    .filter(|c| c.team == 0)
                    .take(4)
                    .enumerate()
                {
                    emit(
                        host,
                        out,
                        E::LoadBattleVoice {
                            character: character.id,
                            slot: slot as u8,
                        },
                    )?;
                }
                let voiced = |c: &&LifecycleCharacter| {
                    self.setup
                        .orders()
                        .iter()
                        .any(|o| BattleId::from(*o) == c.id && o.flags.battle_voice())
                };
                for (index, character) in characters
                    .iter()
                    .filter(|c| c.team != 0)
                    .filter(voiced)
                    .take(2)
                    .enumerate()
                {
                    emit(
                        host,
                        out,
                        E::LoadBattleVoice {
                            character: character.id,
                            slot: 4 + index as u8,
                        },
                    )?;
                }
                emit(host, out, E::CreateTargetCursors)?;
                emit(host, out, E::LoadTechniqueData)?;
                emit(host, out, E::LoadOtherData(2))?;
                emit(
                    host,
                    out,
                    E::LoadTexture {
                        bank: 6,
                        number: 1,
                        slot: 0x18,
                        mask: 0xFFFF,
                        mode: false,
                    },
                )?;
                emit(
                    host,
                    out,
                    E::LoadPaf {
                        slot: 0x18,
                        member: 4,
                    },
                )?;
                self.phase = P::LoadEtcWait;
            }
            P::LoadEtcWait => {
                let loading = qualified(evidence.loading, "battle auxiliary readiness")?;
                let characters =
                    qualified(evidence.characters.as_deref(), "enemy loading statuses")?;
                if loading.trigger_busy & 0xB != 0
                    || characters
                        .iter()
                        .any(|c| c.team != 0 && c.attach_status < 2)
                    || !loading.technique_loaded
                    || !loading.other_data2_loaded
                {
                    return Ok(());
                }
                for number in [8, 0xE, 0x10, 0x15] {
                    window(host, out, number, 1)?;
                }
                flag(host, out, 0x1F41, true)?;
                self.phase = P::AttachEtcStart;
            }
            P::AttachEtcStart => {
                for slot in 1..4 {
                    emit(host, out, E::ReleasePacking(slot))?;
                }
                let characters = qualified(evidence.characters.as_deref(), "enemy attach roster")?;
                for character in characters
                    .iter()
                    .filter(|c| c.team != 0 && !c.order_not_attached)
                {
                    emit(host, out, E::AttachCharacter(character.id))?;
                }
                for character in characters
                    .iter()
                    .filter(|c| c.team != 0 && !c.order_not_attached)
                {
                    emit(
                        host,
                        out,
                        E::AttachCharacterSecond {
                            character: character.id,
                            ambush: self.setup.settings.flags & 1 != 0,
                        },
                    )?;
                }
                emit(host, out, E::MakeTacticsAttackParameters)?;
                emit(host, out, E::MakeItemAttackParameters)?;
                self.phase = P::AttachEtcWait;
            }
            P::AttachEtcWait => {
                let loading = qualified(evidence.loading, "battle cursor readiness")?;
                let characters =
                    qualified(evidence.characters.as_deref(), "enemy running statuses")?;
                if characters
                    .iter()
                    .any(|c| c.team != 0 && c.attach_status == 3)
                    || loading.trigger_busy & 0x98 != 0
                    || !loading.cursors_running
                {
                    return Ok(());
                }
                let finish =
                    FinishCheck::new(self.setup.settings.finish, hero(characters).is_some());
                for effect in finish.initial_effects().iter() {
                    emit(host, out, E::Finish(*effect))?;
                }
                self.finish = Some(finish);
                emit(host, out, E::SetFinishHeld(true))?;
                for number in [8, 0xE, 0x10, 0x15] {
                    let reply = emit(
                        host,
                        out,
                        E::Window {
                            number,
                            message: 0xD,
                            parameter: WindowParameter::ReadyQuery,
                        },
                    )?;
                    if busy(reply)? {
                        return Ok(());
                    }
                }
                flag(host, out, 0x213, false)?;
                flag(host, out, 0x214, true)?;
                self.phase = P::BattleStart;
            }
            P::BattleStart => {
                let flags = qualified(evidence.script_flags, "battle script intro flags")?;
                if flags.intro_low || flags.intro_high {
                    return Ok(());
                }
                let characters = qualified(evidence.characters.as_deref(), "battle start roster")?;
                for character in characters {
                    emit(host, out, E::AttachAttackParameters(character.id))?;
                    if character.has_comthink_control {
                        emit(
                            host,
                            out,
                            E::ActivatePlugin {
                                character: character.id,
                                number: 0x102,
                                mode: 0,
                            },
                        )?;
                    }
                }
                emit(host, out, E::ShowTargetCursors(true))?;
                emit(host, out, E::SetFinishHeld(false))?;
                emit(host, out, E::InitializeAcquisition)?;
                emit(host, out, E::ClearEquipmentPreload)?;
                emit(
                    host,
                    out,
                    E::AppFlags {
                        byte: AppFlagByte::Flags176,
                        clear: 0,
                        set: 0x10,
                    },
                )?;
                load_visible(
                    qualified(evidence.world_clock, "battle texture time band")?,
                    host,
                    out,
                )?;
                self.phase = P::BattleLoop;
            }
            _ => self.drive_active(sync, evidence, host, out)?,
        }
        Ok(())
    }

    fn fix_leaders(
        &self,
        evidence: &BattleEvidence,
        host: &mut impl BattleLifecycleHost,
        out: &mut Vec<BattleEffect>,
    ) -> io::Result<()> {
        let characters = qualified(evidence.characters.as_deref(), "battle leader roster")?;
        let party = qualified(evidence.party, "persistent party leader preference")?;
        let preferred = party
            .into_iter()
            .find(|slot| slot.used)
            .map(|slot| u32::from(slot.number));
        for team in 0..4 {
            if characters.iter().any(|c| c.team == team && c.role != 0) {
                continue;
            }
            let leader = if team == 0 {
                characters
                    .iter()
                    .find(|c| c.team == 0 && preferred == Some(c.id.number))
                    .or_else(|| characters.iter().find(|c| c.team == 0))
            } else {
                characters.iter().find(|c| c.team == team)
            };
            if let Some(leader) = leader {
                emit(host, out, BattleEffect::SetLeader(leader.id))?;
            }
        }
        Ok(())
    }
}

impl BattleRuntime {
    fn result_list(&self) -> u8 {
        ((self.result_word >> 8) & 0x7F) as u8
    }

    /// Starting camp is immediate from the pad's character-control pass.
    /// None is the -1 refusal, with no side effects.
    pub fn start_camp_host(
        &mut self,
        host: &mut impl BattleLifecycleHost,
    ) -> io::Result<Option<RuntimeStep>> {
        if self.phase != BattlePhase::BattleLoop {
            return Ok(None);
        }
        let mut candidate = self.clone();
        let mut step = self.noop();
        candidate.phase = BattlePhase::CampStart;
        candidate.camp_start(host, &mut step.effects)?;
        step.after = candidate.phase;
        *self = candidate;
        Ok(Some(step))
    }

    /// Volty Break checks the pending request and current action, gauge, ailment,
    /// formation membership and target liveness. It does not invent a cooldown or
    /// require the user's own HP to be positive.
    pub fn set_volty_break_host(
        &mut self,
        user: BattleId,
        host: &mut impl BattleLifecycleHost,
    ) -> io::Result<Option<RuntimeStep>> {
        if self.pending_volty.is_some() {
            return Ok(None);
        }
        let evidence = host.observe(self.phase)?;
        let characters = qualified(evidence.characters.as_deref(), "Volty Break eligibility")?;
        if !can_volty(user, characters) {
            return Ok(None);
        }
        let mut candidate = self.clone();
        let mut step = self.noop();
        candidate.pending_volty = Some(PendingVolty { user, script: None });
        emit(
            host,
            &mut step.effects,
            BattleEffect::PushEnvironment(SaveEnvironment::BattleCharacters),
        )?;
        candidate.character_environment = true;
        *self = candidate;
        Ok(Some(step))
    }

    fn drive_active(
        &mut self,
        sync: f32,
        evidence: &BattleEvidence,
        host: &mut impl BattleLifecycleHost,
        out: &mut Vec<BattleEffect>,
    ) -> io::Result<()> {
        use BattleEffect as E;
        use BattlePhase as P;
        match self.phase {
            P::BattleLoop => {
                if self.is_halting(false, evidence) {
                    return Ok(());
                }
                self.elapsed += sync;
                let finish_evidence = qualified(
                    evidence.finish.as_ref(),
                    "finish-check roster/action evidence",
                )?;
                let finish = self.finish.as_mut().ok_or_else(|| {
                    io::Error::new(
                        io::ErrorKind::InvalidData,
                        "battle finish checker was not initialized",
                    )
                })?;
                let evaluation = finish.process(&FinishFrame {
                    elapsed: self.elapsed,
                    characters: &finish_evidence.characters,
                    field_classes: &finish_evidence.field_classes,
                    hero_action: finish_evidence.hero_action,
                });
                for effect in evaluation.effects.iter() {
                    emit(host, out, E::Finish(*effect))?;
                }
                if let Some(result) = evaluation.result {
                    self.result_word = result.word();
                    emit(host, out, E::StoreFinishWord(self.result_word))?;
                }
                if self.result_list() != 0 {
                    self.phase = P::BattlePreEnd;
                    return Ok(());
                }
                if let Some(pending) = &self.pending_volty {
                    let characters =
                        qualified(evidence.characters.as_deref(), "pending Volty Break roster")?;
                    if can_volty(pending.user, characters) {
                        self.phase = P::VoltyBreakStart;
                    } else {
                        // Both request latches intentionally stay set here.
                        self.pop_characters(host, out)?;
                    }
                }
            }
            P::CampStart => self.camp_start(host, out)?,
            P::CampLoop => {
                if qualified(evidence.scene_mode, "camp scene mode")? != 3 {
                    self.phase = P::CampEnd;
                }
            }
            P::CampEnd => {
                self.pop_characters(host, out)?;
                for number in [8, 0xE] {
                    window(host, out, number, 0xB)?;
                }
                for message in [9, 3] {
                    window(host, out, 0x10, message)?;
                }
                window(host, out, 0x15, 0xB)?;
                emit(
                    host,
                    out,
                    E::AppFlags {
                        byte: AppFlagByte::Flags176,
                        clear: 0,
                        set: 0x20,
                    },
                )?;
                self.phase = P::BattleLoop;
            }
            P::VoltyBreakStart => {
                let characters =
                    qualified(evidence.characters.as_deref(), "Volty Break start roster")?;
                let user = self.pending_volty.as_ref().map(|pending| pending.user);
                let Some(user) = user.filter(|user| can_volty(*user, characters)) else {
                    self.pop_characters(host, out)?;
                    self.pending_volty = None;
                    self.phase = P::BattleLoop;
                    return Ok(());
                };
                let character = qualified(
                    characters.iter().find(|c| c.id == user),
                    "validated Volty roster user",
                )?;
                let script = qualified(character.volty_script, "attack-0xC Volty event script")?;
                let target = qualified(character.target, "validated Volty target")?;
                release_visual_set(host, out, true)?;
                if !boolean(
                    emit(host, out, E::StartVoltyScript { user, script })?,
                    "Volty event script allocation",
                )? {
                    // This branches to the same pop/clear path as an ineligible
                    // request; it never enters the script loop.
                    self.pop_characters(host, out)?;
                    self.pending_volty = None;
                    self.phase = P::BattleLoop;
                    return Ok(());
                }
                emit(host, out, E::ClearVoltyScriptFlag4 { user, script })?;
                emit(
                    host,
                    out,
                    E::InvestigatorFlag {
                        character: user,
                        bit: 3,
                    },
                )?;
                emit(
                    host,
                    out,
                    E::InvestigatorFlag {
                        character: target,
                        bit: 5,
                    },
                )?;
                emit(host, out, E::LoadBattleSubMotion(user))?;
                qualified(self.pending_volty.as_mut(), "validated pending Volty")?.script =
                    Some(script);
                self.phase = P::VoltyBreakLoop;
            }
            P::VoltyBreakLoop => {
                let characters =
                    qualified(evidence.characters.as_deref(), "Volty Break active roster")?;
                let user = self.pending_volty.as_ref().map(|pending| pending.user);
                let character = user.and_then(|user| characters.iter().find(|c| c.id == user));
                let Some(character) = character else {
                    self.phase = P::VoltyBreakEnd;
                    return Ok(());
                };
                let flags = qualified(evidence.script_flags, "Volty charge flag")?;
                if flags.charge_volty {
                    let saving = i32::from(character.save_volty_revision).min(100);
                    // Exact f32 operation order and upper-only signed clamp.
                    let cost =
                        (100.0_f32 * ((100 - saving) as f32 / 100.0_f32) + 0.99_f32).trunc() as i32;
                    emit(
                        host,
                        out,
                        E::AddVolty {
                            character: character.id,
                            amount: -(cost as f32),
                        },
                    )?;
                    flag(host, out, 0x1299, false)?;
                }
                if !qualified(evidence.end, "Volty script existence")?.volty_script_live {
                    emit(
                        host,
                        out,
                        E::DetachCharacterData {
                            character: character.id,
                            flags: 0x20,
                        },
                    )?;
                    self.phase = P::VoltyBreakEnd;
                }
            }
            P::VoltyBreakEnd => {
                self.pending_volty = None;
                self.pop_characters(host, out)?;
                load_visible(
                    qualified(evidence.world_clock, "post-Volty texture time band")?,
                    host,
                    out,
                )?;
                self.phase = P::BattleLoop;
            }
            P::BattlePreEnd => self.pre_end(evidence, host, out)?,
            P::BattlePreEndWait => {
                let characters = qualified(
                    evidence.characters.as_deref(),
                    "battle results rebirth statuses",
                )?;
                if characters
                    .iter()
                    .any(|c| c.team == 0 && !c.effect && c.rebirth_wait)
                {
                    return Ok(());
                }
                if !boolean(
                    emit(
                        host,
                        out,
                        E::LiquidateAcquisition {
                            result: self.result_word,
                        },
                    )?,
                    "battle acquisition liquidation",
                )? {
                    return Ok(());
                }
                if qualified(evidence.loading, "battle-end loading triggers")?.trigger_busy & 0x1FF
                    != 0
                {
                    return Ok(());
                }
                emit(
                    host,
                    out,
                    E::SetTask {
                        number: 2,
                        flags: 3,
                    },
                )?;
                flag(host, out, 0x213, true)?;
                flag(host, out, 0x214, false)?;
                self.phase = P::BattleEnd;
            }
            P::BattleEnd => self.battle_end(evidence, host, out)?,
            P::End => {} // The accepted scene mode-1 request is handled at level2.
            _ => {}
        }
        Ok(())
    }

    fn camp_start(
        &mut self,
        host: &mut impl BattleLifecycleHost,
        out: &mut Vec<BattleEffect>,
    ) -> io::Result<()> {
        for number in [8, 0xE] {
            window(host, out, number, 0xA)?;
        }
        for message in [4, 8] {
            window(host, out, 0x10, message)?;
        }
        window(host, out, 0x15, 0xA)?;
        emit(
            host,
            out,
            BattleEffect::PushEnvironment(SaveEnvironment::BattleCharacters),
        )?;
        self.character_environment = true;
        emit(host, out, BattleEffect::PlaySe { bank: 0, number: 5 })?;
        emit(host, out, BattleEffect::ChangeGameMode(3))?;
        self.phase = BattlePhase::CampLoop;
        Ok(())
    }

    fn pop_characters(
        &mut self,
        host: &mut impl BattleLifecycleHost,
        out: &mut Vec<BattleEffect>,
    ) -> io::Result<()> {
        if self.character_environment {
            emit(
                host,
                out,
                BattleEffect::PopEnvironment(SaveEnvironment::BattleCharacters),
            )?;
            self.character_environment = false;
        }
        Ok(())
    }

    fn pop_scene(
        &mut self,
        host: &mut impl BattleLifecycleHost,
        out: &mut Vec<BattleEffect>,
    ) -> io::Result<()> {
        if self.scene_environment {
            emit(
                host,
                out,
                BattleEffect::PopEnvironment(SaveEnvironment::Scene),
            )?;
            self.scene_environment = false;
        }
        Ok(())
    }

    fn pre_end(
        &mut self,
        evidence: &BattleEvidence,
        host: &mut impl BattleLifecycleHost,
        out: &mut Vec<BattleEffect>,
    ) -> io::Result<()> {
        use BattleEffect as E;
        let characters = qualified(evidence.characters.as_deref(), "battle pre-end roster")?;
        let subject = if self.result_list() == 4 {
            hero(characters)
        } else {
            self.killer
                .filter(|id| {
                    characters
                        .iter()
                        .any(|c| c.id == *id && c.attached && c.live)
                })
                .or_else(|| hero(characters))
        };
        emit(
            host,
            out,
            E::SetScriptSubject {
                mode: 1,
                script: 1,
                subject,
            },
        )?;
        // Four separate passes over the same roster: each finishes for every
        // character before the next starts.
        let members = || characters.iter().filter(|c| !c.effect);
        for character in members() {
            emit(host, out, E::DeleteTactics(character.id))?;
            if character.role != 0 {
                emit(host, out, E::StopStartingTactics(character.id))?;
                emit(host, out, E::EndFormation(character.id))?;
            }
        }
        for character in members().filter(|c| c.ailment_cured_by_event) {
            emit(
                host,
                out,
                E::ClearAilment {
                    character: character.id,
                    neglect: false,
                },
            )?;
        }
        for character in members() {
            emit(host, out, E::EndSuck(character.id))?;
        }
        for character in members() {
            emit(host, out, E::AbortFinishSpecialEffects(character.id))?;
        }
        let escaped = self.finish.as_ref().is_some_and(FinishCheck::escaped);
        for character in characters {
            if !escaped {
                emit(
                    host,
                    out,
                    E::ActivatePlugin {
                        character: character.id,
                        number: 0x100,
                        mode: 0,
                    },
                )?;
                emit(host, out, E::StopRotate(character.id))?;
            }
            emit(
                host,
                out,
                E::ActivatePlugin {
                    character: character.id,
                    number: 0x600,
                    mode: 0,
                },
            )?;
            emit(host, out, E::DisablePluginActivation(character.id))?;
        }
        emit(host, out, E::SetConversationEnding(true))?;
        emit(host, out, E::ShowTargetCursors(false))?;
        for number in [8, 0xE, 0x10, 0x15] {
            window(host, out, number, 0xC)?;
        }
        flag(host, out, 0x1F41, false)?;
        emit(host, out, E::ReleaseDataCenterFile(0x98))?;
        if matches!(self.result_list(), 1 | 2) {
            for character in characters.iter().filter(|c| c.team == 0) {
                emit(host, out, E::LoadBattleSubMotion(character.id))?;
            }
            emit(
                host,
                out,
                E::SetTask {
                    number: 5,
                    flags: 2,
                },
            )?;
        }
        self.phase = BattlePhase::BattlePreEndWait;
        Ok(())
    }

    fn battle_end(
        &mut self,
        evidence: &BattleEvidence,
        host: &mut impl BattleLifecycleHost,
        out: &mut Vec<BattleEffect>,
    ) -> io::Result<()> {
        use BattleEffect as E;
        let flags = qualified(evidence.script_flags, "battle-end script flags")?;
        if flags.cleanup {
            let characters =
                qualified(evidence.characters.as_deref(), "battle-end cleanup roster")?;
            for character in characters.iter().filter(|c| c.effect) {
                emit(host, out, E::DeleteCharacter(character.id))?;
                self.character_deleted(character.id);
            }
            // Every member's cure completes before any member is deleted or
            // stopped.
            for character in characters.iter().filter(|c| !c.effect) {
                if character.cure_on_finish_effect && !matches!(character.ailment, 0 | 0xA) {
                    emit(
                        host,
                        out,
                        E::ClearAilment {
                            character: character.id,
                            neglect: true,
                        },
                    )?;
                    emit(host, out, E::CureEffect(character.id))?;
                }
            }
            for character in characters.iter().filter(|c| !c.effect) {
                let delete = if self.result_list() == 4 {
                    !character.controlled
                } else {
                    character.team != 0
                        || !character.attached
                        || (!character.controlled && !character.live)
                };
                if delete {
                    emit(host, out, E::DeleteCharacter(character.id))?;
                    self.character_deleted(character.id);
                } else {
                    emit(host, out, E::StopRotate(character.id))?;
                    emit(
                        host,
                        out,
                        E::SetStandPosition {
                            character: character.id,
                            number: -1,
                        },
                    )?;
                    emit(host, out, E::ClearParticles(character.id))?;
                }
            }
            emit(host, out, E::HideFieldClass(0x1003))?;
            flag(host, out, 0xDA, false)?;
        }
        if flags.pose {
            // Cleanup can delete characters in this same Run; never reuse that roster.
            let current = host.observe(self.phase)?;
            let characters = qualified(current.characters.as_deref(), "battle-end pose roster")?;
            let pose = match self.result_list() {
                1 => Some(5),
                2 => Some(7),
                _ => None,
            };
            if let Some(pose) = pose {
                for character in characters.iter().filter(|c| c.team == 0) {
                    emit(
                        host,
                        out,
                        E::Pose {
                            character: character.id,
                            pose,
                        },
                    )?;
                }
            }
            emit(host, out, E::SetConversationEnding(false))?;
            emit(host, out, E::DeleteConversationRequests)?;
            if self.result_list() == 1 {
                let subject = self
                    .killer
                    .filter(|id| characters.iter().any(|c| c.id == *id && c.live))
                    .or_else(|| hero(characters));
                emit(host, out, E::BattleWinMessage(subject))?;
            }
            emit(host, out, E::SetConversationEnding(true))?;
            flag(host, out, 0xDB, false)?;
        }
        let end = qualified(evidence.end, "battle script/field-preload gates")?;
        // The decrement precedes the flag read: flag frame, then exactly THREE
        // following unpaused battle-end runs. Rearming does not erase a due load.
        if self.field_preload_countdown > 0 {
            self.field_preload_countdown -= 1;
            if self.field_preload_countdown == 0 && !end.event_return_enabled {
                emit(
                    host,
                    out,
                    E::LoadMap {
                        map: self.return_map & 0x3FF,
                        mode: 1,
                        preload: true,
                    },
                )?;
            }
        }
        if flags.preload_field {
            self.field_preload_countdown = 3;
            flag(host, out, 0x11A8, false)?;
        }
        if !end.battle_script_live {
            emit(host, out, E::ChangeGameMode(1))?;
            flag(host, out, 0x63, true)?;
            self.phase = BattlePhase::End;
        }
        Ok(())
    }

    /// The task watcher invokes this independently of the paused battle main run.
    /// Exactly five remaining characters still require another step-0 invocation.
    pub fn task_end_host(
        &mut self,
        host: &mut impl BattleLifecycleHost,
    ) -> io::Result<TaskEndStep> {
        if self.teardown_step == 2 {
            return Ok(TaskEndStep {
                complete: true,
                effects: Vec::new(),
            });
        }
        let mut candidate = self.clone();
        candidate.release_requested = true;
        let mut out = Vec::new();
        let complete = if candidate.teardown_step == 0 {
            let evidence = host.observe(candidate.phase)?;
            let characters = qualified(evidence.characters.as_deref(), "TaskEnd battle roster")?;
            for character in characters.iter().take(5) {
                emit(host, &mut out, BattleEffect::DeleteCharacter(character.id))?;
                candidate.character_deleted(character.id);
            }
            if characters.len() < 5 {
                candidate.teardown_step = 1;
            }
            false
        } else {
            if integer(
                emit(host, &mut out, BattleEffect::DeleteAllCharacters(1))?,
                "TaskEnd field character deletion",
            )? == 1
            {
                *self = candidate;
                return Ok(TaskEndStep {
                    complete: false,
                    effects: out,
                });
            }
            candidate.teardown(host, &mut out)?;
            true
        };
        *self = candidate;
        Ok(TaskEndStep {
            complete,
            effects: out,
        })
    }

    fn teardown(
        &mut self,
        host: &mut impl BattleLifecycleHost,
        out: &mut Vec<BattleEffect>,
    ) -> io::Result<()> {
        use BattleEffect as E;
        emit(host, out, E::RevivePersistentKnockedOutPersons)?;
        emit(host, out, E::ReleaseTask(3))?;
        emit(host, out, E::ReleaseTask(5))?;
        self.setup.set_locked(false);
        emit(host, out, E::SettingsLocked(false))?;
        flag(host, out, 0xDC, false)?;
        for slot in [0x18, 0x19] {
            emit(host, out, E::ReleaseTexture(slot))?;
        }
        emit(host, out, E::ReleasePaf(0x18))?;
        emit(host, out, E::DeleteBattleManagers)?;
        self.finish = None;
        self.killer = None;
        self.pending_volty = None;
        self.pop_characters(host, out)?;
        emit(
            host,
            out,
            E::StopScripts {
                number: -1,
                mode: 1,
            },
        )?;
        release_visible(host, out)?;
        for kind in [3, 5, 6] {
            emit(host, out, E::ReleaseCharacterParameters(kind))?;
        }
        emit(host, out, E::ReleaseCharacterParameters(1))?;
        emit(host, out, E::ReleaseDataCenterFile(0x98))?;
        emit(host, out, E::ReleaseOtherData(2))?;
        emit(host, out, E::ReleaseEndlessData)?;
        emit(host, out, E::InitializeCharacterAlgorithms)?;
        emit(host, out, E::BackgroundFlags { clear: 2, set: 0 })?;
        emit(host, out, E::ClearBackgroundCameraFlags)?;
        emit(host, out, E::FadeOutAllSe)?;
        emit(
            host,
            out,
            E::AppFlags {
                byte: AppFlagByte::Flags177,
                clear: 0x20,
                set: 0,
            },
        )?;
        emit(host, out, E::StopWindowsForTask(4))?;
        self.teardown_step = 2;
        Ok(())
    }
}

fn can_volty(user: BattleId, characters: &[LifecycleCharacter]) -> bool {
    characters.iter().find(|c| c.id == user).is_some_and(|c| {
        c.action_can_volty
            && c.volty_percent >= 1.0
            && c.ailment_can_attack
            && !c.formation_member
            && c.target
                .is_some_and(|target| characters.iter().any(|c| c.id == target && c.live))
    })
}

fn qualified<T>(value: Option<T>, description: &str) -> io::Result<T> {
    value.ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::Unsupported,
            format!("{description} unavailable"),
        )
    })
}

fn emit(
    host: &mut impl BattleLifecycleHost,
    out: &mut Vec<BattleEffect>,
    effect: BattleEffect,
) -> io::Result<BattleReply> {
    let reply = host.execute(&effect)?;
    out.push(effect);
    Ok(reply)
}

fn boolean(reply: BattleReply, description: &str) -> io::Result<bool> {
    match reply {
        BattleReply::Boolean(value) => Ok(value),
        _ => Err(io::Error::new(
            io::ErrorKind::Unsupported,
            format!("unexpected {description} reply"),
        )),
    }
}

fn integer(reply: BattleReply, description: &str) -> io::Result<i32> {
    match reply {
        BattleReply::Integer(value) => Ok(value),
        _ => Err(io::Error::new(
            io::ErrorKind::Unsupported,
            format!("unexpected {description} reply"),
        )),
    }
}

fn busy(reply: BattleReply) -> io::Result<bool> {
    match reply {
        BattleReply::WindowBusy(value) => Ok(value),
        _ => Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "unexpected battle-window readiness reply",
        )),
    }
}

fn flag(
    host: &mut impl BattleLifecycleHost,
    out: &mut Vec<BattleEffect>,
    number: u32,
    value: bool,
) -> io::Result<()> {
    emit(host, out, BattleEffect::ConfigFlag { number, value }).map(|_| ())
}

fn window(
    host: &mut impl BattleLifecycleHost,
    out: &mut Vec<BattleEffect>,
    number: u16,
    message: u32,
) -> io::Result<()> {
    emit(
        host,
        out,
        BattleEffect::Window {
            number,
            message,
            parameter: WindowParameter::None,
        },
    )
    .map(|_| ())
}

fn activate(
    host: &mut impl BattleLifecycleHost,
    out: &mut Vec<BattleEffect>,
    character: BattleId,
    number: u16,
) -> io::Result<bool> {
    let result = boolean(
        emit(
            host,
            out,
            // Party and additional actor loads activate the battle AI with 1.
            // Its process loads normally but holds AI until the
            // battle-start state reactivates the same object with 0.
            BattleEffect::ActivatePlugin {
                character,
                number,
                mode: u32::from(number == 0x102),
            },
        )?,
        "battle plugin activation",
    )?;
    if !result {
        emit(host, out, BattleEffect::DeleteCharacter(character))?;
    }
    Ok(result)
}

fn hero(characters: &[LifecycleCharacter]) -> Option<BattleId> {
    characters.iter().find(|c| c.hero).map(|c| c.id)
}

fn load_visible(
    clock: u32,
    host: &mut impl BattleLifecycleHost,
    out: &mut Vec<BattleEffect>,
) -> io::Result<()> {
    let band = (clock / 36_000).min(3);
    for (number, slot) in [(0x1F + band, 0xA), (0x23, 0xB), (0x24, 0xC)] {
        emit(
            host,
            out,
            BattleEffect::LoadTexture {
                bank: 0,
                number,
                slot,
                mask: 0xFFFF,
                mode: true,
            },
        )?;
    }
    emit(
        host,
        out,
        BattleEffect::LoadPaf {
            slot: 0xA,
            member: 5,
        },
    )?;
    emit(host, out, BattleEffect::LoadOtherData(1))?;
    emit(host, out, BattleEffect::LoadFaceIcons)?;
    emit(host, out, BattleEffect::LoadTalk { slot: 1, kind: 5 })?;
    emit(host, out, BattleEffect::LoadTalk { slot: 2, kind: 3 })?;
    Ok(())
}

fn release_visual_set(
    host: &mut impl BattleLifecycleHost,
    out: &mut Vec<BattleEffect>,
    typed_talk: bool,
) -> io::Result<()> {
    for slot in 0xA..=0xC {
        emit(host, out, BattleEffect::ReleaseTexture(slot))?;
    }
    emit(host, out, BattleEffect::ReleasePaf(0xA))?;
    if typed_talk {
        emit(
            host,
            out,
            BattleEffect::ReleaseTalkIfKind { slot: 1, kind: 5 },
        )?;
        emit(
            host,
            out,
            BattleEffect::ReleaseTalkIfKind { slot: 2, kind: 3 },
        )?;
    } else {
        emit(host, out, BattleEffect::ReleaseTalk(1))?;
        emit(host, out, BattleEffect::ReleaseTalk(2))?;
    }
    Ok(())
}

fn release_visible(
    host: &mut impl BattleLifecycleHost,
    out: &mut Vec<BattleEffect>,
) -> io::Result<()> {
    release_visual_set(host, out, true)?;
    emit(host, out, BattleEffect::ReleaseDataCenterFile(0xB8))?;
    emit(host, out, BattleEffect::ReleaseOtherData(1))?;
    Ok(())
}

/// The common character load table, through its zero character sentinel.
fn common_character_loads() -> Vec<CharacterLoadOrder> {
    const ROWS: [(u32, u32); 35] = [
        (0x10FA1, 0x1401),
        (0x10FA2, 0x1401),
        (0x10FA3, 0x1401),
        (0x10FA4, 0x1401),
        (0x10FA5, 0x1401),
        (0x10FA6, 0x1401),
        (0x10FA7, 0x1401),
        (0x10FA8, 0x1401),
        (0x10FA9, 0x1401),
        (0x10FAA, 0x1401),
        (0x10FAB, 0x1401),
        (0x10FB4, 0x11401),
        (0x10FC3, 0x1401),
        (0x10FCB, 0x11401),
        (0x10FD6, 0x1401),
        (0x10FE0, 0x1401),
        (0x11003, 0x11401),
        (0x21003, 0),
        (0x11026, 0x11401),
        (0x11028, 0x11401),
        (0x11029, 0x1401),
        (0x11030, 0x1401),
        (0x1104F, 0x1401),
        (0x11088, 0x1401),
        (0x11089, 0x1401),
        (0x10FE7, 0x1401),
        (0x1108A, 0x10000),
        (0x1108B, 0x1401),
        (0x1108C, 0x1401),
        (0x1108D, 0x11401),
        (0x1108E, 0x11401),
        (0x10FAE, 0x1401),
        (0x110A3, 0x1401),
        (0x10FD2, 0x11401),
        (0x110C5, 0),
    ];
    ROWS.into_iter()
        .map(|(first, second)| CharacterLoadOrder {
            character: first as u16,
            model: (first >> 16) as u16,
            animation: second as u16,
            action: (second >> 16) as u16,
        })
        .collect()
}

#[cfg(test)]
#[path = "../../tests/unit/combat/runtime.rs"]
mod tests;
