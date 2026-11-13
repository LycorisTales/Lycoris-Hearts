//! Bounded file IO owner for ordinary save/load UI. No simulation state or RNG.
use lycoris_engine::normal_save::{SaveDecision, SaveGame, SaveOutcome, SaveStore, SlotStatus};
use std::{
    io,
    path::Path,
    sync::mpsc::{self, Receiver, TryRecvError},
    thread,
};

/// A selected source owns one save namespace, even with an explicit base path.
/// Flat files and other regions are never searched as fallback slots.
pub(crate) fn store_for_build(
    root: &Path,
    build: lycoris_core::GameBuild,
) -> io::Result<SaveStore> {
    let directory = match build {
        lycoris_core::GameBuild::Usa => "eng",
        lycoris_core::GameBuild::Japan => "jpn",
        _ => {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "Invalid game source",
            ));
        }
    };
    Ok(SaveStore::new(root.join(directory)))
}

#[derive(Debug)]
pub(crate) enum Operation {
    Catalog,
    Load {
        slot: u8,
    },
    SaveNative {
        slot: u8,
        bytes: Vec<u8>,
        decision: SaveDecision,
    },
}

#[derive(Debug)]
pub(crate) enum Output {
    Catalog(Vec<SlotStatus>),
    Loaded(SaveGame),
    Saved(SaveOutcome),
}

#[derive(Debug)]
pub(crate) struct Completion {
    pub sequence: u64,
    pub result: io::Result<Output>,
}

struct Pending {
    sequence: u64,
    receiver: Receiver<io::Result<Output>>,
}

/// At most one owned job, including an unconsumed completion. A caller must
/// poll that completion before submitting another; pending work is never lost
/// or replaced. Dropping the bridge does not cancel a started atomic write.
pub(crate) struct SaveLoadIo {
    store: SaveStore,
    pending: Option<Pending>,
}

impl SaveLoadIo {
    pub fn new(store: SaveStore) -> Self {
        Self {
            store,
            pending: None,
        }
    }

    pub fn pending_sequence(&self) -> Option<u64> {
        self.pending.as_ref().map(|job| job.sequence)
    }

    pub fn start(&mut self, sequence: u64, operation: Operation) -> io::Result<()> {
        if self.pending.is_some() {
            return Err(io::Error::new(
                io::ErrorKind::AlreadyExists,
                "save/load IO already has a pending operation or completion",
            ));
        }
        let store = self.store.clone();
        let (sender, receiver) = mpsc::sync_channel(1);
        thread::Builder::new()
            .name(format!("lycoris-save-load-{sequence}"))
            .spawn(move || {
                let result = match operation {
                    Operation::Catalog => store.list_slots().map(Output::Catalog),
                    Operation::Load { slot } => store.load(slot).map(|save| {
                        // The slot's mod list (beside it) warns about mods
                        // that are not active now; the load continues.
                        if let Ok(path) = store.slot_path(slot) {
                            crate::mods_load::check_sidecar(slot, &path);
                        }
                        Output::Loaded(save)
                    }),
                    Operation::SaveNative {
                        slot,
                        bytes,
                        decision,
                    } => store.save_native(slot, &bytes, decision).map(|outcome| {
                        // The save file keeps the game's own format; the
                        // active mods are listed beside it.
                        if outcome == SaveOutcome::Saved
                            && let Ok(path) = store.slot_path(slot)
                        {
                            crate::mods_load::record_sidecar(&path);
                        }
                        Output::Saved(outcome)
                    }),
                };
                // A closed UI has no receiver. The completed write retains its
                // normal atomic outcome and is not repeated to deliver a reply.
                let _ = sender.send(result);
            })?;
        self.pending = Some(Pending { sequence, receiver });
        Ok(())
    }

    /// Nonblocking. A panicked/disconnected worker becomes a failed completion
    /// carrying the original sequence, so the UI cannot remain busy forever.
    pub fn poll(&mut self) -> Option<Completion> {
        let job = self.pending.as_ref()?;
        let result = match job.receiver.try_recv() {
            Ok(result) => result,
            Err(TryRecvError::Empty) => return None,
            Err(TryRecvError::Disconnected) => Err(io::Error::new(
                io::ErrorKind::BrokenPipe,
                "save/load IO worker disconnected before replying",
            )),
        };
        let sequence = job.sequence;
        self.pending = None;
        Some(Completion { sequence, result })
    }
}

#[cfg(test)]
#[path = "../tests/unit/save_load_io/tests.rs"]
mod tests;

pub(crate) fn native_save_timestamp_utc()
-> io::Result<lycoris_engine::normal_save_native::NativeSaveTimestamp> {
    utc_timestamp_at(std::time::SystemTime::now())
}

fn utc_timestamp_at(
    time: std::time::SystemTime,
) -> io::Result<lycoris_engine::normal_save_native::NativeSaveTimestamp> {
    use lycoris_engine::normal_save_native::NativeSaveTimestamp;
    let seconds = time
        .duration_since(std::time::UNIX_EPOCH)
        .map_err(|_| {
            io::Error::new(
                io::ErrorKind::InvalidInput,
                "save clock precedes Unix epoch",
            )
        })?
        .as_secs();
    let days = i64::try_from(seconds / 86400).map_err(|_| {
        io::Error::new(
            io::ErrorKind::InvalidInput,
            "save clock exceeds civil date range",
        )
    })?;
    // Gregorian 400-year eras; March is month0 so leap day ends the year.
    let z = days.checked_add(719468).ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::InvalidInput,
            "save clock exceeds civil date range",
        )
    })?;
    let era = z / 146097;
    let day_of_era = z - era * 146097;
    let year_of_era =
        (day_of_era - day_of_era / 1460 + day_of_era / 36524 - day_of_era / 146096) / 365;
    let mut year = year_of_era + era * 400;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let march_month = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * march_month + 2) / 5 + 1;
    let month = march_month + if march_month < 10 { 3 } else { -9 };
    year += i64::from(month <= 2);
    let year = u16::try_from(year).map_err(|_| {
        io::Error::new(
            io::ErrorKind::InvalidInput,
            "save clock year exceeds timestamp representation",
        )
    })?;
    Ok(NativeSaveTimestamp {
        year,
        month: month as u8,
        day: day as u8,
        hour: ((seconds / 3600) % 24) as u8,
        minute: ((seconds / 60) % 60) as u8,
        second: (seconds % 60) as u8,
    })
}

#[cfg(test)]
#[path = "../tests/unit/save_load_io/clock_tests.rs"]
mod clock_tests;
