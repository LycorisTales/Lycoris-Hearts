//! Picture faults and degrades, counted on stderr.
//!
//! A fault that leaves one item out of a picture, or that fails a picture,
//! must show in the game's log, and must not flood it when it repeats on
//! every picture. Each distinct fault is printed in full the first time, and
//! afterwards only when its count reaches a power of two (2, 4, 8, ...), with
//! the count. The presenter's notes drawer is a separate, in-window list.
use std::{collections::BTreeMap, sync::Mutex};

/// Distinct faults counted on their own. Any later one shares one count.
const MAX_FAULTS: usize = 256;
/// How much of a message identifies a fault.
const KEY_CHARS: usize = 160;
/// The shared count of faults met after the table filled.
const OVERFLOW: &str = "picture.fault-log-full";

#[derive(Debug, Default)]
pub(crate) struct FaultLog {
    counts: BTreeMap<String, u64>,
}

impl FaultLog {
    pub(crate) const fn new() -> Self {
        Self {
            counts: BTreeMap::new(),
        }
    }

    /// Count one occurrence and return the line to print, if this one prints.
    ///
    /// A fault is its `code` plus its `message` with the digits taken out, so
    /// the same fault on another tick counts as the same fault, and a
    /// different cause under one code still prints its own first line.
    pub(crate) fn record(&mut self, code: &str, message: &str) -> Option<String> {
        match self.count(code, message)? {
            1 => Some(format!("presenter: {message}")),
            count => Some(format!("presenter: {message} [{code} x{count}]")),
        }
    }

    /// Count one occurrence, keyed as [`Self::record`] keys it, and return the
    /// count when this one prints: the first, then each power of two.
    pub(crate) fn count(&mut self, code: &str, message: &str) -> Option<u64> {
        let mut key = format!("{code}|");
        let digitless = message.chars().filter(|c| !c.is_ascii_digit());
        key.extend(digitless.take(KEY_CHARS));
        if self.counts.len() >= MAX_FAULTS && !self.counts.contains_key(&key) {
            key = OVERFLOW.to_owned();
        }
        let count = self.counts.entry(key).or_insert(0);
        *count = count.saturating_add(1);
        let count = *count;
        count.is_power_of_two().then_some(count)
    }
}

static LOG: Mutex<FaultLog> = Mutex::new(FaultLog::new());

/// Report one picture fault or degrade on stderr: the first occurrence in
/// full, then at power-of-two counts. `message` is the whole line and by
/// convention starts with `code`; a count line names the code either way.
pub(crate) fn report(code: &str, message: &str) {
    let line = match LOG.lock() {
        Ok(mut log) => log.record(code, message),
        Err(poisoned) => poisoned.into_inner().record(code, message),
    };
    if let Some(line) = line {
        eprintln!("{line}");
    }
}

#[cfg(test)]
#[path = "../tests/unit/fault_log/tests.rs"]
mod tests;
