//! Immutable SEQW preparation for the qualified Csd/Csm owner.
//! Source access remains outside Run and physical audio callbacks. Bank bodies
//! selected here carry their content identities into the retained sound work.
use lycoris_audio::bank::SeBank;
use lycoris_core::DiskIndex;
use lycoris_engine::native_sound::{
    NativeSoundBankAdmission, NativeVocalBank, RECORDING_LANES, SOUND_BANK_LIMIT, SOUND_WORK_LIMIT,
};
use lycoris_formats::{
    revision::SourceRevision,
    seqw::{self, SOUND_KINDS, SoundIndex},
    source::{AssetSource, DEFAULT_READ_LIMIT, open_source},
};
use std::{
    collections::BTreeMap,
    io,
    path::{Path, PathBuf},
    sync::Arc,
};

const INDEX_LIMIT: u64 = 8 * 1024 * 1024;
const VOCAL_BANKS: [u32; 5] = [515060, 654040, 658040, 658060, 658070];
const VOCAL_PROGRAMS: [u16; 4] = [4133, 4134, 4135, 4136];

#[derive(Clone, PartialEq, Eq, PartialOrd, Ord)]
struct Key {
    slot: i32,
    kind: u8,
    alias: u32,
    primary: Option<PathBuf>,
    other: Option<PathBuf>,
    lanes: [Option<bool>; RECORDING_LANES],
}
struct SelectedSource {
    source: Box<dyn AssetSource>,
    index: Option<SoundIndex>,
    revision: SourceRevision,
}
#[derive(Default)]
pub(super) struct Cache {
    index: Option<SoundIndex>,
    revision: Option<SourceRevision>,
    selected: BTreeMap<PathBuf, SelectedSource>,
    banks: BTreeMap<Key, NativeSoundBankAdmission>,
}

impl Cache {
    /// `other` is the recording tracks' other-language source and `lanes`
    /// each track's route for this bank: `None` off, `Some(true)` the other
    /// source, `Some(false)` the game's own.
    #[allow(clippy::too_many_arguments)]
    pub fn prepare(
        &mut self,
        source: &dyn AssetSource,
        slot: i32,
        kind: u8,
        alias: u32,
        primary: Option<&Path>,
        other: Option<&Path>,
        lanes: [Option<bool>; RECORDING_LANES],
    ) -> io::Result<Option<NativeSoundBankAdmission>> {
        let key = Key {
            slot,
            kind,
            alias,
            primary: primary.map(Path::to_path_buf),
            other: other.map(Path::to_path_buf),
            lanes,
        };
        // A retained admission was read between two revision checks when it
        // was prepared, and returning it reads no source bytes. Every frame asks
        // again for each bank the sound driver holds (four in a battle), so
        // checking the image here would cost two canonicalize + metadata round
        // trips per bank on every battle frame. A miss still checks before and
        // after its read.
        if let Some(bank) = self.banks.get(&key) {
            return Ok(Some(bank.clone()));
        }
        let revision = source.revision()?;
        if self.revision.as_ref().is_some_and(|old| old != &revision) {
            return Err(invalid("native sound source changed after preparation"));
        }
        self.revision = Some(revision.clone());
        let original = match slot {
            0 => Some(read_disk(source, DiskIndex(seqw::KEEP_SE_DISK))?),
            8 => match seqw::map_bank(source, alias, SOUND_BANK_LIMIT)? {
                seqw::MapSlot::Bank(bytes) => Some(bytes.into()),
                _ => None,
            },
            _ => read_indexed(source, &mut self.index, kind, alias)?,
        };
        let Some(original) = original else {
            source.validate_revision(&revision)?;
            if !matches!(slot, -3..=-1) {
                return Ok(None);
            }
            // Sound-effect banks -1/-2/-3 read their body per request. The
            // sound-data lookup answers -1 for an alias the kind's table lacks and
            // for one whose slot sizes to zero, and the play request then returns
            // before any sound call. That is a definite answer, not a missing
            // preparation: admit it as an absent source.
            let admission = NativeSoundBankAdmission::absent(slot, kind, alias);
            admission.validate()?;
            while self.banks.len() >= 64 {
                let Some(old) = self.banks.keys().next().cloned() else {
                    break;
                };
                self.banks.remove(&old);
            }
            self.banks.insert(key, admission.clone());
            return Ok(Some(admission));
        };
        let spoken =
            matches!(kind, 0 | 4) && matches!(slot, 1..=7) || matches!(kind, 1..=3) && slot < 0;
        let bytes = if spoken && let Some(path) = primary {
            self.read_selected(path, kind, alias)?
                .ok_or_else(|| invalid("required selected primary sound bank is missing"))?
        } else {
            original.clone()
        };
        let _ = SeBank::load_shared(slot, format!("native source:{kind}/{alias}"), bytes.clone())?;
        let vocal = if kind == 5
            && VOCAL_BANKS.contains(&alias)
            && let Some(path) = primary
        {
            let body = self
                .read_selected(path, kind, alias)?
                .ok_or_else(|| invalid("required selected event vocal bank is missing"))?;
            let _ = SeBank::load_shared(slot, "native event vocal validation", body.clone())?;
            Some(vocal_bank(body, VOCAL_PROGRAMS.as_slice()))
        } else {
            None
        };
        // Each recording track takes the other release or the game's own for
        // every spoken family the primary-language route also selects:
        // battle voice banks (kinds 0/4, the battle voice file slots),
        // sound-effect -2/-3 file vocals (kinds 1/2), page dialogue (kind 3)
        // and the classified crowd-vocal programs of the five event banks.
        // Ordinary SE and music stay shared.
        let vocal_event = kind == 5 && VOCAL_BANKS.contains(&alias);
        let programs: &[u16] = if vocal_event { &VOCAL_PROGRAMS } else { &[] };
        let alternates = match other {
            Some(path) if spoken || vocal_event => {
                let other = if lanes.contains(&Some(true)) {
                    match self.read_selected(path, kind, alias)? {
                        Some(body) => {
                            if kind != 3 {
                                let _ = SeBank::load_shared(
                                    slot,
                                    "native recording vocal validation",
                                    body.clone(),
                                )?;
                            }
                            Some(vocal_bank(body, programs))
                        }
                        None => None,
                    }
                } else {
                    None
                };
                let own = lanes
                    .contains(&Some(false))
                    .then(|| vocal_bank(original.clone(), programs));
                lanes.map(|lane| match lane? {
                    true => other.clone(),
                    false => own.clone(),
                })
            }
            _ => Default::default(),
        };
        let admission = NativeSoundBankAdmission {
            slot,
            kind,
            alias,
            content_sha256: lycoris_formats::sac::work::hash(&bytes),
            bytes,
            vocal,
            alternates,
        };
        admission.validate()?;
        source.validate_revision(&revision)?;
        for selected in self.selected.values() {
            selected.source.validate_revision(&selected.revision)?;
        }
        let size = retained(&admission);
        if size > SOUND_WORK_LIMIT {
            return Err(invalid(
                "native sound preparation exceeds retained byte budget",
            ));
        }
        while self.banks.len() >= 64
            || self
                .banks
                .values()
                .map(retained)
                .sum::<usize>()
                .saturating_add(size)
                > SOUND_WORK_LIMIT
        {
            let Some(old) = self.banks.keys().next().cloned() else {
                break;
            };
            self.banks.remove(&old);
        }
        self.banks.insert(key, admission.clone());
        Ok(Some(admission))
    }
    fn read_selected(
        &mut self,
        path: &Path,
        kind: u8,
        alias: u32,
    ) -> io::Result<Option<Arc<Vec<u8>>>> {
        if !self.selected.contains_key(path) {
            if self.selected.len() >= 2 {
                return Err(invalid(
                    "native audio supports only the primary and recording sources",
                ));
            }
            let source = open_source(path, DEFAULT_READ_LIMIT)?;
            let revision = source.revision()?;
            self.selected.insert(
                path.to_path_buf(),
                SelectedSource {
                    source,
                    index: None,
                    revision,
                },
            );
        }
        let selected = self.selected.get_mut(path).unwrap();
        selected.source.validate_revision(&selected.revision)?;
        let bytes = read_indexed(selected.source.as_ref(), &mut selected.index, kind, alias)?;
        selected.source.validate_revision(&selected.revision)?;
        Ok(bytes)
    }
}
fn vocal_bank(bytes: Arc<Vec<u8>>, programs: &[u16]) -> NativeVocalBank {
    NativeVocalBank {
        content_sha256: lycoris_formats::sac::work::hash(&bytes),
        bytes,
        programs: programs.into(),
    }
}
/// Bytes one admission holds, each shared allocation counted once.
fn retained(bank: &NativeSoundBankAdmission) -> usize {
    let mut seen: Vec<&Arc<Vec<u8>>> = vec![&bank.bytes];
    for value in bank.vocal.iter().chain(bank.alternates.iter().flatten()) {
        if !seen.iter().any(|old| Arc::ptr_eq(old, &value.bytes)) {
            seen.push(&value.bytes);
        }
    }
    seen.iter().map(|bytes| bytes.len()).sum()
}
fn read_disk(source: &dyn AssetSource, disk: DiskIndex) -> io::Result<Arc<Vec<u8>>> {
    let size = source.size(disk)?;
    if size == 0 || size > SOUND_BANK_LIMIT as u64 {
        return Err(invalid("native sound disk extent exceeds source bounds"));
    }
    let bytes = source.read_range(disk, 0, size)?;
    if bytes.len() as u64 != size {
        return Err(io::Error::new(
            io::ErrorKind::UnexpectedEof,
            "short native sound bank",
        ));
    }
    Ok(bytes.into())
}
fn read_indexed(
    source: &dyn AssetSource,
    index: &mut Option<SoundIndex>,
    kind: u8,
    alias: u32,
) -> io::Result<Option<Arc<Vec<u8>>>> {
    let descriptor = SOUND_KINDS
        .iter()
        .find(|entry| entry.kind == u32::from(kind))
        .ok_or_else(|| invalid("native sound source kind is outside its table"))?;
    if index.is_none() {
        *index = Some(SoundIndex::load(source, INDEX_LIMIT)?);
    }
    let table = index.as_ref().unwrap().table(descriptor)?;
    let Ok(slot) = table.slot_of(alias) else {
        return Ok(None);
    };
    let Some(span) = table.span(slot, source.size(table.disk())?)? else {
        return Ok(None);
    };
    let size = span.end - span.start;
    // Slot i is sized from slot i+1, so a slot that shares its successor's
    // offset has size zero. The sound-data lookup returns -1 for it exactly as
    // for an absent alias: no file load, no SPU upload. Treat it as no body,
    // not as an error.
    if size == 0 {
        return Ok(None);
    }
    if size > SOUND_BANK_LIMIT as u64 {
        return Err(invalid("native indexed sound extent exceeds source bounds"));
    }
    let bytes = source.read_range(table.disk(), span.start, size)?;
    if bytes.len() as u64 != size {
        return Err(io::Error::new(
            io::ErrorKind::UnexpectedEof,
            "short indexed native sound bank",
        ));
    }
    Ok(Some(bytes.into()))
}
fn invalid(detail: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, detail)
}

#[cfg(test)]
#[path = "../tests/unit/native_sound_banks/tests.rs"]
mod tests;
