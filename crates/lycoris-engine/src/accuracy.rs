//! Execution qualification, separate from opcode routing and visit counters.
use std::{fmt, io};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
pub enum AccuracyPolicy {
    #[default]
    Strict,
    /// Explicit inspection policy; continuing does not mean the game accepts it.
    Preview,
}

/// A semantic consumer's result. Pending is owned work, not unsupported work.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum SemanticOutcome {
    Applied,
    NativeNoOp,
    Pending,
    Unsupported(UnsupportedBehavior),
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct UnsupportedBehavior {
    pub finding: String,
    pub form: String,
    pub tick: u64,
    pub opcode: Option<u8>,
    pub offset: Option<usize>,
    pub slot: Option<usize>,
    pub script: Option<u32>,
}

impl UnsupportedBehavior {
    pub fn new(finding: &str, form: impl Into<String>, tick: u64) -> Self {
        Self {
            finding: finding.into(),
            form: form.into(),
            tick,
            opcode: None,
            offset: None,
            slot: None,
            script: None,
        }
    }

    pub fn into_error(self) -> io::Error {
        io::Error::new(io::ErrorKind::Unsupported, self)
    }
}

impl fmt::Display for UnsupportedBehavior {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "accuracy stop [{}] tick {}", self.finding, self.tick)?;
        if let Some(opcode) = self.opcode {
            write!(f, " opcode {opcode:#04x}")?;
        }
        if let Some(offset) = self.offset {
            write!(f, " offset {offset:#x}")?;
        }
        if let Some(slot) = self.slot {
            write!(f, " slot {slot}")?;
        }
        if let Some(script) = self.script {
            write!(f, " script {script}")?;
        }
        write!(f, ": {}", self.form)
    }
}

impl std::error::Error for UnsupportedBehavior {}

/// Host diagnostics, not emulated state. Each owner must name a safe fallback
/// before it may continue; a failed partially applied Run cannot be swallowed.
#[derive(Debug, Clone, Default, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct PreviewLimitations {
    counts: std::collections::BTreeMap<String, u64>,
}

impl PreviewLimitations {
    pub fn encounter(
        &mut self,
        policy: AccuracyPolicy,
        fault: UnsupportedBehavior,
        map: Option<u32>,
        action: &str,
    ) -> io::Result<Option<String>> {
        if policy == AccuracyPolicy::Strict {
            return Err(fault.into_error());
        }
        let key = format!(
            "{}:{map:?}:{:?}:{}:{action}",
            fault.finding, fault.opcode, fault.form
        );
        let shared_overflow = self.counts.len() >= 1024 && !self.counts.contains_key(&key);
        let key = if shared_overflow {
            "diagnostic-capacity-overflow".to_owned()
        } else {
            key
        };
        let count = self.counts.entry(key).or_default();
        *count = count.saturating_add(1);
        // First and powers of two avoid per-frame console/file I/O. The shared
        // overflow count cannot be attributed to the currently reported form.
        if !count.is_power_of_two() {
            return Ok(None);
        }
        Ok(Some(format!(
            "accuracy limitation mode=preview code={} tick={} map={map:?} opcode={:?} offset={:?} slot={:?} script={:?} count={} counter_scope={} reason={} continuation={} qualification=preview-fallback-not-engine-accurate",
            fault.finding,
            fault.tick,
            fault.opcode,
            fault.offset,
            fault.slot,
            fault.script,
            count,
            if shared_overflow {
                "shared_overflow"
            } else {
                "form"
            },
            fault.form,
            action,
        )))
    }

    pub fn counts(&self) -> &std::collections::BTreeMap<String, u64> {
        &self.counts
    }
}

#[cfg(test)]
#[path = "../tests/unit/accuracy/preview_tests.rs"]
mod preview_tests;
