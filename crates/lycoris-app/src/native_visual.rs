//! Source-qualified ordinary virtual GS admission and portable retained media.
//! Accepted events, rather than world-tick parity, own FIELD and Copy order.
use lycoris_engine::world::global_visual::{
    CopyConfig, CopyOperation, CopyPlan, GlobalVisualState, MainLoopPlan, ORDINARY_USA_VIRTUAL_GS,
    RebuildResult,
};
use lycoris_render::antialias_copy::{CompletedDisplay, CompletedSource, PortableHistory};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
struct PlanWire {
    generation: u64,
    bank: u8,
    blend_bits: u32,
}
impl From<CopyPlan> for PlanWire {
    fn from(plan: CopyPlan) -> Self {
        Self {
            generation: plan.generation,
            bank: plan.packet_bank,
            blend_bits: plan.blend_bits,
        }
    }
}
impl PlanWire {
    fn decode(self, config: CopyConfig) -> Result<CopyPlan, String> {
        CopyPlan::compile(config, self.blend_bits, self.generation, self.bank)
            .map_err(|error| error.to_string())
    }
}

/// CPU raw/pending/built state is independent of the asynchronous video heads.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct CpuWire {
    raw_bits: u32,
    enabled: bool,
    pending: bool,
    writer: u64,
    build: u64,
    active_bank: u8,
    plans: [Option<PlanWire>; 2],
    progressive: bool,
    main_loop_serial: u64,
    swap_plan: Option<PlanWire>,
    rebuild: (u8, u64, u8),
    provider: [u8; 32],
    persistence: Option<Vec<u32>>,
    /// MainLoop of the latest SystemParaCode_001 sceGsResetGraph (124174).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    reset_graph: Option<u64>,
}
impl CpuWire {
    fn from_owner(owner: &GlobalVisualState) -> Result<Self, String> {
        if !owner.source_qualified_video() {
            return Err("native video has no qualified CPU owner".into());
        }
        let config = owner
            .config
            .ok_or("qualified native CPU owner has no configuration")?;
        let provider = owner
            .video_provider
            .ok_or("qualified native CPU owner has no provider")?;
        let rebuild = match owner
            .main_loop
            .map(|phase| phase.rebuilt)
            .unwrap_or(RebuildResult::NotRequested)
        {
            RebuildResult::NotRequested => (0, 0, 0),
            RebuildResult::NoBuffer => (1, 0, 0),
            RebuildResult::Built { generation, bank } => (2, generation, bank),
        };
        Ok(Self {
            raw_bits: owner.blend_bits,
            enabled: owner.enabled,
            pending: owner.rebuild_requested,
            writer: owner.writer_serial,
            build: owner.build_serial,
            active_bank: owner.active_bank,
            plans: owner.plans.map(|plan| plan.map(Into::into)),
            progressive: config.progressive,
            main_loop_serial: owner.main_loop_serial,
            swap_plan: owner
                .main_loop
                .and_then(|phase| phase.swap_plan)
                .map(Into::into),
            rebuild,
            provider,
            persistence: owner.persistence.map(|state| state.words()),
            reset_graph: owner.reset_graph,
        })
    }
    fn decode(&self) -> Result<GlobalVisualState, String> {
        if self.provider != ORDINARY_USA_VIRTUAL_GS
            || self.active_bank > 1
            || self.enabled != (f32::from_bits(self.raw_bits) != 0.0)
        {
            return Err(
                "native CPU media descriptor has inconsistent source/raw/bank state".into(),
            );
        }
        let config = CopyConfig::ordinary(self.progressive);
        let mut plans = [None; 2];
        for (bank, wire) in self.plans.iter().enumerate() {
            if let Some(wire) = wire {
                let plan = wire.decode(config)?;
                if usize::from(plan.packet_bank) != bank || plan.generation > self.build {
                    return Err("native CPU media contains an inconsistent compiled bank".into());
                }
                plans[bank] = Some(plan);
            }
        }
        let active =
            plans[usize::from(self.active_bank)].ok_or("native CPU media has no active bank")?;
        if active.generation != self.build {
            return Err("native CPU active bank does not own build head".into());
        }
        // InitializeDB(true) in this MainLoop's Run (276D6C) deleted the CDB
        // its rebuild (2B5374) compiled and built bank 0 afresh (2B5D38).
        let reset_this_loop = self.reset_graph == Some(self.main_loop_serial);
        let rebuilt = match self.rebuild {
            (0, 0, 0) => RebuildResult::NotRequested,
            (1, 0, 0) => RebuildResult::NoBuffer,
            (2, generation, bank)
                if (generation == self.build && bank == self.active_bank)
                    || (reset_this_loop && generation < self.build && bank <= 1) =>
            {
                RebuildResult::Built { generation, bank }
            }
            _ => return Err("native CPU media has an inconsistent early rebuild".into()),
        };
        let swap_plan = self.swap_plan.map(|plan| plan.decode(config)).transpose()?;
        if swap_plan.is_some_and(|plan| plan.generation > self.build) {
            return Err("native CPU Swap descriptor exceeds its build head".into());
        }
        Ok(GlobalVisualState {
            blend_bits: self.raw_bits,
            enabled: self.enabled,
            rebuild_requested: self.pending,
            writer_serial: self.writer,
            build_serial: self.build,
            event_serial: 0,
            copy_serial: 0,
            config: Some(config),
            active_bank: self.active_bank,
            plans,
            last_queued: None,
            main_loop_serial: self.main_loop_serial,
            main_loop: (self.main_loop_serial != 0).then_some(MainLoopPlan {
                serial: self.main_loop_serial,
                swap_plan,
                rebuilt,
            }),
            video_provider: Some(self.provider),
            persistence: self
                .persistence
                .as_deref()
                .map(
                    lycoris_engine::world::global_visual::persistence::PersistenceState::from_words,
                )
                .transpose()
                .map_err(|error| error.to_string())?,
            reset_graph: self.reset_graph,
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct PreparedStamp {
    pub tick: u64,
    pub identity: [u8; 32],
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
struct SourceWire {
    generation: u64,
    tick: u64,
    identity: [u8; 32],
}
impl From<CompletedSource> for SourceWire {
    fn from(source: CompletedSource) -> Self {
        Self {
            generation: source.generation,
            tick: source.tick,
            identity: source.prepared_identity,
        }
    }
}
impl SourceWire {
    fn decode(self) -> Result<CompletedSource, String> {
        if self.generation == 0 || self.identity == [0; 32] {
            return Err("native media lacks its completed Draw identity".into());
        }
        Ok(CompletedSource {
            generation: self.generation,
            tick: self.tick,
            prepared_identity: self.identity,
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
struct OperationWire {
    sequence: u64,
    source: SourceWire,
    plan: PlanWire,
    field: u8,
}
impl From<CopyOperation> for OperationWire {
    fn from(operation: CopyOperation) -> Self {
        Self {
            sequence: operation.sequence,
            source: SourceWire {
                generation: operation.source_generation,
                tick: operation.source_tick,
                identity: operation.prepared_identity,
            },
            plan: operation.plan.into(),
            field: operation.field,
        }
    }
}
impl OperationWire {
    fn decode(self, config: CopyConfig) -> Result<CopyOperation, String> {
        let source = self.source.decode()?;
        if self.sequence == 0 || self.field > 1 || (config.progressive && self.field != 0) {
            return Err("native media has inconsistent Copy sequence/FIELD".into());
        }
        Ok(CopyOperation {
            sequence: self.sequence,
            source_generation: source.generation,
            source_tick: source.tick,
            prepared_identity: source.prepared_identity,
            plan: self.plan.decode(config)?,
            field: self.field,
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
enum EventKind {
    Startup,
    MainLoop,
    SwapCopy,
    DrawSubmitted,
    FinishPainting,
    Prepared,
    Half,
    VSync,
    AutoCopy,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
struct Event {
    serial: u64,
    kind: EventKind,
    field: u8,
    main_loop: u64,
    source: u64,
    copy: u64,
}

/// A bounded event journal keeps an explicit hashed prefix and the last1024
/// events. Retiring its prefix never erases the completed S/H causal heads.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
struct Journal {
    prefix_serial: u64,
    prefix_hash: [u8; 32],
    head_hash: [u8; 32],
    events: std::collections::VecDeque<Event>,
}
impl Journal {
    fn append(&mut self, event: Event) -> Result<(), String> {
        let last = self
            .events
            .back()
            .map_or(self.prefix_serial, |event| event.serial);
        if event.serial != last.checked_add(1).ok_or("native event serial overflow")? {
            return Err("native event journal is missing or repeating an event".into());
        }
        self.head_hash = event_hash(self.head_hash, event);
        self.events.push_back(event);
        if self.events.len() > 1024 {
            let retired = self
                .events
                .pop_front()
                .ok_or("native event prefix retirement lost its head")?;
            self.prefix_serial = retired.serial;
            self.prefix_hash = event_hash(self.prefix_hash, retired);
        }
        Ok(())
    }
    fn validate(&self, head: u64) -> Result<(), String> {
        if self.events.len() > 1024 || (self.prefix_serial == 0 && self.prefix_hash != [0; 32]) {
            return Err("native video journal has an invalid bounded prefix".into());
        }
        let mut serial = self.prefix_serial;
        let mut hash = self.prefix_hash;
        for event in &self.events {
            serial = serial
                .checked_add(1)
                .ok_or("native event serial overflow")?;
            if event.serial != serial || event.field > 1 {
                return Err("native video journal is not contiguous".into());
            }
            hash = event_hash(hash, *event);
        }
        if serial != head || hash != self.head_hash {
            return Err("native video journal head/hash mismatch".into());
        }
        Ok(())
    }
}
fn event_hash(prior: [u8; 32], event: Event) -> [u8; 32] {
    let mut hash = lycoris_core::sha256::Sha256::new();
    hash.update(&prior);
    for word in [
        event.serial,
        event.kind as u64,
        u64::from(event.field),
        event.main_loop,
        event.source,
        event.copy,
    ] {
        hash.update(&word.to_le_bytes());
    }
    hash.finish()
}
fn image_hash(bytes: &[u8]) -> [u8; 32] {
    let mut hash = lycoris_core::sha256::Sha256::new();
    hash.update(bytes);
    hash.finish()
}
fn display_stamp(operation: CopyOperation) -> CompletedDisplay {
    CompletedDisplay {
        sequence: operation.sequence,
        source: CompletedSource {
            generation: operation.source_generation,
            tick: operation.source_tick,
            prepared_identity: operation.prepared_identity,
        },
        plan_generation: operation.plan.generation,
        plan_bank: operation.plan.packet_bank,
        field: operation.field,
    }
}

#[derive(Debug, Clone)]
pub(crate) struct NativeVideo {
    pub cpu: GlobalVisualState,
    pub prepared: PreparedStamp,
    pub completed: Option<CompletedSource>,
    pub last_copy: Option<CopyOperation>,
    pub submitted: Option<CompletedSource>,
    config: CopyConfig,
    field: u8,
    vsync: u64,
    event_serial: u64,
    copy_serial: u64,
    finished: bool,
    half: bool,
    journal: Journal,
}
impl NativeVideo {
    pub fn new(cpu: &GlobalVisualState, prepared: PreparedStamp) -> Result<Self, String> {
        let validated = CpuWire::from_owner(cpu)?.decode()?;
        let config = validated
            .config
            .ok_or("native startup has no configuration")?;
        if prepared.identity == [0; 32] {
            return Err("native startup prepared picture has no identity".into());
        }
        let mut video = Self {
            cpu: cpu.clone(),
            prepared,
            completed: None,
            last_copy: None,
            submitted: None,
            config,
            field: 1,
            vsync: 0,
            event_serial: 0,
            copy_serial: 0,
            finished: false,
            half: false,
            journal: Journal::default(),
        };
        video.record(EventKind::Startup)?;
        Ok(video)
    }
    pub fn config(&self) -> CopyConfig {
        self.config
    }
    /// Read-only debug witness at the native H capture, before window paint.
    /// It neither drains a Draw receipt nor admits any video event.
    pub fn capture_receipt(&self) -> Result<serde_json::Value, String> {
        Ok(serde_json::json!({
            "schema": 1,
            "cpu": CpuWire::from_owner(&self.cpu)?,
            "prepared": self.prepared,
            "completed": self.completed.map(SourceWire::from),
            "last_copy": self.last_copy.map(OperationWire::from),
            "submitted": self.submitted.map(SourceWire::from),
            "field": self.field, "vsync": self.vsync,
            "event_serial": self.event_serial, "copy_serial": self.copy_serial,
            "finished": self.finished, "half": self.half,
            "journal_head_hash": self.journal.head_hash,
        }))
    }
    fn record(&mut self, kind: EventKind) -> Result<(), String> {
        self.event_serial = self
            .event_serial
            .checked_add(1)
            .ok_or("native event serial overflow")?;
        self.journal.append(Event {
            serial: self.event_serial,
            kind,
            field: self.field,
            main_loop: self.cpu.main_loop_serial,
            source: self.completed.map_or(0, |source| source.generation),
            copy: self.copy_serial,
        })
    }
    pub fn draw_submitted(&mut self, picture: PreparedStamp) -> Result<CompletedSource, String> {
        if self.submitted.is_some() || picture.identity == [0; 32] {
            return Err("native Draw has an outstanding receipt or no prepared identity".into());
        }
        let generation = self.completed.map_or(Ok(1), |source| {
            source
                .generation
                .checked_add(1)
                .ok_or("native Draw generation overflow")
        })?;
        let source = CompletedSource {
            generation,
            tick: picture.tick,
            prepared_identity: picture.identity,
        };
        self.submitted = Some(source);
        self.record(EventKind::DrawSubmitted)?;
        Ok(source)
    }
    pub fn finish(&mut self, receipt: CompletedSource) -> Result<(), String> {
        if self.submitted != Some(receipt) {
            return Err("native FinishPainting names another submitted Draw".into());
        }
        self.submitted = None;
        self.completed = Some(receipt);
        self.finished = true;
        self.record(EventKind::FinishPainting)
    }
    fn copy_with(&mut self, plan: CopyPlan, kind: EventKind) -> Result<CopyOperation, String> {
        plan.validate().map_err(|error| error.to_string())?;
        let source = self.completed.ok_or("native Copy has no completed S")?;
        if plan.config != self.config() {
            return Err("native Copy packet belongs to another video mode".into());
        }
        self.copy_serial = self
            .copy_serial
            .checked_add(1)
            .ok_or("native Copy sequence overflow")?;
        let operation = CopyOperation {
            sequence: self.copy_serial,
            source_generation: source.generation,
            source_tick: source.tick,
            prepared_identity: source.prepared_identity,
            plan,
            field: if self.config().progressive {
                0
            } else {
                self.field
            },
        };
        self.last_copy = Some(operation);
        self.record(kind)?;
        Ok(operation)
    }
    /// A real whole-target bootstrap Copy is required; accumulating AA cannot
    /// infer H from a final screenshot or substitute an all-zero allocation.
    pub fn startup_copy(&mut self) -> Result<CopyOperation, String> {
        let plan = self
            .cpu
            .main_loop
            .and_then(|phase| phase.swap_plan)
            .or(self.cpu.plans[usize::from(self.cpu.active_bank)])
            .ok_or("native startup has no compiled Copy")?;
        if plan.enabled && plan.coefficient != 128 {
            return Err("native startup accumulating AA requires a retained H anchor".into());
        }
        self.copy_with(plan, EventKind::SwapCopy)
    }
    /// The first Copy after SystemParaCode_001's sceGsResetGraph: the new
    /// CDB's bank 0 (InitializeDB 2B5D38), built with the AA enable its
    /// constructor zeroes (12A3EC), so it overwrites the new H whole. The
    /// MainLoop's Swap plan belonged to the deleted CDB.
    pub fn reset_copy(&mut self) -> Result<CopyOperation, String> {
        let plan = self.cpu.plans[usize::from(self.cpu.active_bank)]
            .ok_or("native video reset has no compiled Copy")?;
        if plan.enabled {
            return Err("native video reset Copy is not the new CDB's disabled bank 0".into());
        }
        self.copy_with(plan, EventKind::SwapCopy)
    }
    pub fn main_loop(&mut self, cpu: &GlobalVisualState) -> Result<Option<CopyOperation>, String> {
        CpuWire::from_owner(cpu)?.decode()?;
        if self.submitted.is_some() {
            return Err("native Swap did not wait for its prior Draw receipt".into());
        }
        let expected_serial = self
            .cpu
            .main_loop_serial
            .checked_add(1)
            .ok_or("native MainLoop serial overflow")?;
        if cpu.config != self.cpu.config || cpu.main_loop_serial != expected_serial {
            return Err(format!(
                "native MainLoop admission skipped a prepared CPU boundary: prepared_tick={} expected_serial={} actual_serial={} expected_config={:?} actual_config={:?}",
                self.prepared.tick,
                expected_serial,
                cpu.main_loop_serial,
                self.cpu.config,
                cpu.config
            ));
        }
        if cpu.main_loop.and_then(|phase| phase.swap_plan)
            != self.cpu.plans[usize::from(self.cpu.active_bank)]
        {
            return Err("native Swap does not retain the preceding CPU active bank".into());
        }
        self.cpu = cpu.clone();
        self.finished = false;
        self.half = false;
        self.record(EventKind::MainLoop)?;
        cpu.main_loop
            .and_then(|phase| phase.swap_plan)
            .map(|plan| self.copy_with(plan, EventKind::SwapCopy))
            .transpose()
    }
    pub fn prepared_and_half(&mut self, prepared: PreparedStamp) -> Result<(), String> {
        if prepared.identity == [0; 32] {
            return Err("native prepared list has no identity".into());
        }
        self.prepared = prepared;
        self.record(EventKind::Prepared)?;
        self.half = true;
        self.record(EventKind::Half)
    }
    /// Virtual GS FIELD starts1 on mode reset; interlaced events swap it,
    /// progressive events set it. USA ISR then reads this retained bit. These
    /// events are accepted host video events, never tick parity.
    pub fn vsync(
        &mut self,
        manager_present: bool,
        painting_enabled: bool,
        secondary_enabled_auto: bool,
        sync_without_sound_busy: bool,
    ) -> Result<Option<CopyOperation>, String> {
        self.vsync = self
            .vsync
            .checked_add(1)
            .ok_or("native VSync sequence overflow")?;
        self.field = if self.config().progressive {
            1
        } else {
            self.field ^ 1
        };
        self.record(EventKind::VSync)?;
        if self.config().progressive
            || self.half
            || !self.finished
            || !manager_present
            || !painting_enabled
            || secondary_enabled_auto
            || sync_without_sound_busy
        {
            return Ok(None);
        }
        let plan = self.cpu.plans[usize::from(self.cpu.active_bank)]
            .ok_or("native AutoDisp has no active packet")?;
        self.copy_with(plan, EventKind::AutoCopy).map(Some)
    }
    pub fn export(
        &self,
        source: Vec<u8>,
        history: Vec<u8>,
        persistence: PersistenceMediaState,
    ) -> Result<NativeMediaState, String> {
        if self.submitted.is_some() {
            return Err("native media cut has an outstanding Draw receipt".into());
        }
        let completed = self
            .completed
            .ok_or("native media cut has no completed S")?;
        let operation = self
            .last_copy
            .ok_or("native media cut has no retained H Copy")?;
        let mut joined = self.cpu.clone();
        joined.event_serial = self.event_serial;
        joined.copy_serial = self.copy_serial;
        joined.last_queued = Some(operation);
        PortableHistory::from_drained_images(
            ORDINARY_USA_VIRTUAL_GS,
            &joined,
            completed,
            Some(display_stamp(operation)),
            Some(operation),
            source.clone(),
            history.clone(),
        )
        .map_err(|error| error.to_string())?;
        let media = NativeMediaState {
            schema: 2,
            cpu: CpuWire::from_owner(&self.cpu)?,
            prepared: self.prepared,
            completed: completed.into(),
            last_copy: operation.into(),
            field: self.field,
            vsync: self.vsync,
            event_serial: self.event_serial,
            copy_serial: self.copy_serial,
            finished: self.finished,
            half: self.half,
            journal: self.journal.clone(),
            source_hash: image_hash(&source),
            history_hash: image_hash(&history),
            source,
            history,
            persistence,
        };
        media.validate()?;
        Ok(media)
    }
}

/// No GPU addresses, epochs, host window sizes or adapter objects cross a save.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub(crate) struct PersistenceMediaState {
    /// None retains CPersistence+97's uninitialized state. An initialized
    /// history is always the native128x256 PSMCT32 image, even when disabled.
    pub history: Option<Vec<u8>>,
    hash: Option<[u8; 32]>,
    /// The CPersistence restart count this +97 state belongs to; a later
    /// InitializePersist (USA 2B5A40) makes the next Draw initialise.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub restarts: u32,
}
fn is_zero(value: &u32) -> bool {
    *value == 0
}
impl PersistenceMediaState {
    pub fn new(history: Option<Vec<u8>>) -> Result<Self, String> {
        let state = Self {
            hash: history.as_deref().map(image_hash),
            history,
            restarts: 0,
        };
        state.validate()?;
        Ok(state)
    }
    /// The history as the pass holds it, under its adopted restart count.
    pub fn from_pass(
        pass: &crate::persistence_pass::PersistencePass,
        history: Option<Vec<u8>>,
    ) -> Result<Self, String> {
        let mut state = Self::new(history)?;
        state.restarts = pass.restarts();
        Ok(state)
    }
    pub fn validate(&self) -> Result<(), String> {
        match (&self.history, self.hash) {
            (None, None) => Ok(()),
            (Some(bytes), Some(hash))
                if bytes.len() == 128 * 256 * 4 && image_hash(bytes) == hash =>
            {
                Ok(())
            }
            _ => Err("native persistence history has an invalid extent or content hash".into()),
        }
    }
}

/// CPersistence also belongs to the ordinary presentation path, independently
/// of the optional full virtual GS S/H owner. The stamp identifies the already
/// completed Draw: restoring that picture composites without another capture.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct PersistenceDrawMediaState {
    /// Movies may own the display after the last scene Draw. The CPU save cut
    /// advances independently while these pixels and their origin stay held.
    pub cut_tick: u64,
    pub prepared: PreparedStamp,
    pub pixels: PersistenceMediaState,
}
impl PersistenceDrawMediaState {
    pub fn validate(&self, target: u64) -> Result<(), String> {
        if self.cut_tick != target
            || self.prepared.tick > target
            || self.prepared.identity == [0; 32]
        {
            return Err("persistence media does not name the saved prepared picture".into());
        }
        self.pixels.validate()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct NativeMediaState {
    schema: u32,
    cpu: CpuWire,
    prepared: PreparedStamp,
    completed: SourceWire,
    last_copy: OperationWire,
    field: u8,
    vsync: u64,
    event_serial: u64,
    copy_serial: u64,
    finished: bool,
    half: bool,
    journal: Journal,
    source_hash: [u8; 32],
    history_hash: [u8; 32],
    pub source: Vec<u8>,
    pub history: Vec<u8>,
    pub persistence: PersistenceMediaState,
}
impl NativeMediaState {
    /// The game's own progressive-scan mode was on when this was saved.
    pub(crate) fn progressive(&self) -> bool {
        self.cpu.progressive
    }
    pub fn validate(&self) -> Result<(), String> {
        let cpu = self.cpu.decode()?;
        let config = cpu
            .config
            .ok_or("native retained media has no video mode")?;
        let source = self.completed.decode()?;
        let operation = self.last_copy.decode(config)?;
        self.persistence.validate()?;
        if self.schema != 2
            || self.field > 1
            || self.prepared.identity == [0; 32]
            || self.prepared.tick != cpu.main_loop_serial
            || operation.sequence != self.copy_serial
            || operation.source_generation > source.generation
            || source
                .generation
                .saturating_sub(operation.source_generation)
                > 1
            || source.tick > self.prepared.tick
            || operation.plan.generation > cpu.build_serial
            || self.source.len() != 576 * 416 * 4
            || self.history.len() != 640 * config.display_height as usize * 4
            || image_hash(&self.source) != self.source_hash
            || image_hash(&self.history) != self.history_hash
        {
            return Err(
                "native retained media schema/heads/images do not form a drained cut".into(),
            );
        }
        if Some(operation.plan) != cpu.main_loop.and_then(|phase| phase.swap_plan)
            && Some(operation.plan) != cpu.plans[usize::from(cpu.active_bank)]
        {
            return Err(
                "native retained H names neither the old Swap packet nor current Auto packet"
                    .into(),
            );
        }
        self.journal.validate(self.event_serial)?;
        if self.journal.events.back().is_some_and(|event| {
            event.field != self.field
                || event.main_loop != cpu.main_loop_serial
                || event.source != source.generation
                || event.copy != self.copy_serial
        }) {
            return Err("native video event head does not join its completed media heads".into());
        }
        let mut joined = cpu;
        joined.event_serial = self.event_serial;
        joined.copy_serial = self.copy_serial;
        joined.last_queued = Some(operation);
        PortableHistory::from_drained_images(
            ORDINARY_USA_VIRTUAL_GS,
            &joined,
            source,
            Some(display_stamp(operation)),
            Some(operation),
            self.source.clone(),
            self.history.clone(),
        )
        .map_err(|error| error.to_string())?;
        Ok(())
    }
    /// The regenerated next prepared list is checked without Draw or Copy;
    /// imported H remains the first displayed image even with a pending setter.
    pub fn restore(
        &self,
        cpu: &GlobalVisualState,
        prepared: PreparedStamp,
    ) -> Result<NativeVideo, String> {
        self.validate()?;
        if self.cpu != CpuWire::from_owner(cpu)? || prepared != self.prepared {
            return Err(
                "native retained media does not match the restored CPU/prepared boundary".into(),
            );
        }
        let config = cpu.config.ok_or("native restored CPU has no video mode")?;
        Ok(NativeVideo {
            cpu: cpu.clone(),
            prepared,
            completed: Some(self.completed.decode()?),
            last_copy: Some(self.last_copy.decode(config)?),
            submitted: None,
            config,
            field: self.field,
            vsync: self.vsync,
            event_serial: self.event_serial,
            copy_serial: self.copy_serial,
            finished: self.finished,
            half: self.half,
            journal: self.journal.clone(),
        })
    }
    pub fn target_tick(&self) -> u64 {
        self.prepared.tick
    }
}

#[cfg(test)]
#[path = "../tests/unit/native_visual/tests.rs"]
mod tests;
