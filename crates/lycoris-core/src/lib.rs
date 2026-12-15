//! Shared identifiers and diagnostics. No game state, window or device ownership.
pub mod digest;
pub mod file;
pub mod frustum;
pub mod landscape;
pub mod r5900;
pub mod snapshot;
use serde::{Deserialize, Serialize};

macro_rules! id {
    ($name:ident, $repr:ty) => {
        #[derive(
            Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize,
        )]
        pub struct $name(pub $repr);
    };
}
id!(DiskIndex, u32);
id!(ArchiveMember, u32);
id!(EventId, u16);
id!(ScriptId, u16);
id!(Tick, u64);
id!(SessionGeneration, u64);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum GameBuild {
    Usa,
    Japan,
    Debug,
    Unknown,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum EvidenceClass {
    MigrationEquivalence,
    EngineEvidence,
    Unresolved,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub enum Severity {
    Info,
    Warning,
    Error,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DiagnosticEvent {
    pub severity: Severity,
    pub code: String,
    pub message: String,
    pub build: GameBuild,
    pub source: Option<String>,
    pub event: Option<EventId>,
    pub script: Option<ScriptId>,
    pub opcode: Option<u8>,
    pub tick: Option<Tick>,
}
