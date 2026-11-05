//! Immutable sound-bank admission used by the scene's CheckLoading(0x40).
use lycoris_audio::bank::SeBank;
use lycoris_core::digest::Digest;
use lycoris_engine::world::SoundBankAdmission;
use lycoris_formats::{
    revision::SourceRevision,
    seqw::{SOUND_KINDS, Seqw, SoundIndex},
    source::AssetSource,
};
use std::{collections::BTreeMap, io};

#[derive(Default)]
pub(super) struct Cache {
    index: Option<SoundIndex>,
    admitted: BTreeMap<(u8, u32), Option<SoundBankAdmission>>,
    revision: Option<SourceRevision>,
}

impl Cache {
    pub fn prepare(
        &mut self,
        source: &dyn AssetSource,
        kind: u8,
        alias: u32,
    ) -> io::Result<Option<SoundBankAdmission>> {
        if !matches!(kind, 0 | 4 | 5) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "combat sound-bank source kind is invalid",
            ));
        }
        if let Some(admission) = self.admitted.get(&(kind, alias)) {
            return Ok(*admission);
        }
        let revision = source.revision()?;
        if self
            .revision
            .as_ref()
            .is_some_and(|previous| *previous != revision)
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "combat sound source changed between bank admissions",
            ));
        }
        if self.index.is_none() {
            self.index = Some(SoundIndex::load(source, super::VOICE_INDEX_LIMIT)?);
        }
        let entry = SOUND_KINDS
            .iter()
            .find(|entry| entry.kind == u32::from(kind))
            .ok_or_else(|| io::Error::other("combat sound kind has no index descriptor"))?;
        let table = self.index.as_ref().unwrap().table(entry)?;
        // USA GetSoundDatas returns -1 for a zero-sized slot (2A9174) exactly
        // as for an absent alias (2A9148); LoadEventSeFile and
        // LoadBattleVoiceFile then load nothing. Both are "no source" here.
        let range = table
            .slot_of(alias)
            .ok()
            .map(|slot| table.span(slot, source.size(table.disk())?))
            .transpose()?
            .flatten()
            .filter(|range| range.end > range.start);
        let admission = if let Some(range) = range {
            let size = range.end - range.start;
            if size > super::VOICE_BODY_LIMIT {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "combat sound-bank extent exceeds source bounds",
                ));
            }
            let bytes = source.read_range(table.disk(), range.start, size)?;
            let mut hash = Digest::new();
            hash.update(&bytes);
            let content_digest = hash.finish();
            let bank = Seqw::parse(&bytes)?.sequence_bank()?;
            if !bank.indexed {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "resident EE sound bank does not have the native indexed sequence table",
                ));
            }
            let sequence_count = u32::try_from(bank.id_count).map_err(|_| {
                io::Error::new(io::ErrorKind::InvalidData, "resident sound count overflow")
            })?;
            // Load validates SEQW/HD/BD addressing, matching the playback bank
            // reader. The engine retains the completion, not a device buffer.
            let _ = SeBank::load(0, format!("source:{kind}/{alias}"), bytes)?;
            Some(SoundBankAdmission {
                content_digest,
                bytes: size,
                sequence_count,
            })
        } else {
            None
        };
        source.validate_revision(&revision)?;
        self.revision = Some(revision);
        self.admitted.insert((kind, alias), admission);
        Ok(admission)
    }
}
