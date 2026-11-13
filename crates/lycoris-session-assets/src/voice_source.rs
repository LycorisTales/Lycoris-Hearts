use lycoris_engine::world::VoiceLength;
use lycoris_formats::{
    seqw::{SOUND_KINDS, SoundIndex},
    source::{AssetSource, DEFAULT_READ_LIMIT, open_source},
};
use std::{
    collections::{BTreeMap, VecDeque},
    io,
    path::{Path, PathBuf},
};

/// Bytes the kind-3 sound index may reach, matching the primary reader's.
const VOICE_INDEX_LIMIT: u64 = 8 * 1024 * 1024;
/// Bytes one voice container may reach, matching the primary reader's.
const VOICE_BODY_LIMIT: u64 = 64 * 1024 * 1024;
/// Container bodies kept for an immediate repeat. The audio service owns its
/// own copy of every delivered body, so this is a read-avoidance window, not
/// a second session-long library.
pub const RECENT_CONTAINERS: usize = 4;

/// The newest few container bodies, oldest first. Lookups refresh recency;
/// inserting past [`RECENT_CONTAINERS`] drops the oldest body.
#[derive(Debug, Default)]
pub(crate) struct RecentContainers {
    entries: VecDeque<(u32, Vec<u8>)>,
}

impl RecentContainers {
    pub(crate) fn get(&mut self, alias: u32) -> Option<&[u8]> {
        let index = self.entries.iter().position(|(held, _)| *held == alias)?;
        let entry = self.entries.remove(index)?;
        self.entries.push_back(entry);
        self.entries.back().map(|(_, bytes)| bytes.as_slice())
    }

    pub(crate) fn insert(&mut self, alias: u32, bytes: Vec<u8>) -> &[u8] {
        self.entries.retain(|(held, _)| *held != alias);
        while self.entries.len() >= RECENT_CONTAINERS {
            self.entries.pop_front();
        }
        self.entries.push_back((alias, bytes));
        self.entries
            .back()
            .map_or(&[], |(_, bytes)| bytes.as_slice())
    }

    pub(crate) fn contains(&self, alias: u32) -> bool {
        self.entries.iter().any(|(held, _)| *held == alias)
    }

    pub(crate) fn len(&self) -> usize {
        self.entries.len()
    }

    pub(crate) fn retained_bytes(&self) -> usize {
        self.entries.iter().map(|(_, bytes)| bytes.capacity()).sum()
    }
}

/// One kind-3 alias, as the second source holds it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SecondaryVoice {
    pub alias: u32,

    pub container: Vec<u8>,
}

/// The second voice asset source: a read-only folder or ISO that answers
/// kind-3 aliases and nothing else.
pub struct SecondaryVoiceSource {
    path: PathBuf,
    source: Box<dyn AssetSource>,
    index: Option<SoundIndex>,
    lengths: crate::VoiceLengths,
    /// Whether each alias asked for so far resolved. Only the answer is kept:
    /// an authored absence is never re-read, and the counters below describe
    /// distinct aliases exactly as when every body was retained.
    resolved: BTreeMap<u32, bool>,
    /// The newest container bodies, so a page spoken twice in a row is one
    /// read. Older bodies are re-read from the read-only source on demand;
    /// before this bound every voiced line of a session stayed resident here
    /// beside the audio service's own copy. The byte total of distinct
    /// resolutions is reported by [`Self::bytes_read`].
    recent: RecentContainers,
    bytes_read: u64,
    hits: u64,
    misses: u64,
}

impl std::fmt::Debug for SecondaryVoiceSource {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("SecondaryVoiceSource")
            .field("path", &self.path)
            .field("hits", &self.hits)
            .field("misses", &self.misses)
            .field("bytes_read", &self.bytes_read)
            .finish()
    }
}

impl SecondaryVoiceSource {
    /// Open a folder or an ISO, read-only. The sound index is **not** read
    /// here: it is read on the first alias, so opening a source that is never
    /// asked for a voice costs one handle and nothing else.
    pub fn open(path: &Path) -> io::Result<Self> {
        let source = open_source(path, DEFAULT_READ_LIMIT)?;
        Ok(Self {
            path: path.to_path_buf(),
            source,
            index: None,
            lengths: crate::VoiceLengths::new(),
            resolved: BTreeMap::new(),
            recent: RecentContainers::default(),
            bytes_read: 0,
            hits: 0,
            misses: 0,
        })
    }

    #[must_use]
    pub fn path(&self) -> &Path {
        &self.path
    }
    #[must_use]
    pub fn hits(&self) -> u64 {
        self.hits
    }
    #[must_use]
    pub fn misses(&self) -> u64 {
        self.misses
    }
    #[must_use]
    pub fn bytes_read(&self) -> u64 {
        self.bytes_read
    }

    /// The build the second source identifies as, so a report can state that
    /// lane 2 really is the other release rather than the same disc twice.
    pub fn build(&self) -> io::Result<lycoris_core::GameBuild> {
        Ok(lycoris_formats::build::identify(self.source.as_ref())?.build)
    }

    /// One sentence for a report or the settings panel.
    pub fn describe(&self) -> String {
        let build = match self.build() {
            Ok(build) => format!("{build:?}"),
            Err(error) => format!("unidentified ({error})"),
        };
        format!(
            "second voice source {} [{build}]: {} alias(es) resolved, {} unresolved, {} byte(s) \
             read",
            self.path.display(),
            self.hits,
            self.misses,
            self.bytes_read
        )
    }

    /// The body length of one kind-3 alias in this source, through the same
    /// SEQW/zone/ADPCM chain the primary provider uses.
    pub fn length(&mut self, alias: u32) -> io::Result<Option<VoiceLength>> {
        let Self {
            source, lengths, ..
        } = self;
        lengths.length(source.as_ref(), alias)
    }

    /// The lip envelope decoded beside one kind-3 alias's body length in this
    /// source: the mouth keys of this release's take.
    pub fn lip(
        &mut self,
        alias: u32,
    ) -> io::Result<Option<lycoris_engine::world::VoiceLipEnvelope>> {
        let Self {
            source, lengths, ..
        } = self;
        lengths.lip(source.as_ref(), alias)
    }

    /// The container bytes for one kind-3 alias, or `None` when this source
    /// does not carry the line — which is what a line voiced in one language
    /// only looks like.
    pub fn container(&mut self, alias: u32) -> io::Result<Option<&[u8]>> {
        match self.resolved.get(&alias) {
            Some(false) => return Ok(None),
            Some(true) if self.recent.contains(alias) => return Ok(self.recent.get(alias)),
            _ => {}
        }
        let first = !self.resolved.contains_key(&alias);
        let Some(bytes) = read_kind_three(self.source.as_ref(), &mut self.index, alias)? else {
            if first {
                self.misses = self.misses.saturating_add(1);
            }
            self.resolved.insert(alias, false);
            return Ok(None);
        };
        if first {
            self.hits = self.hits.saturating_add(1);
            self.bytes_read = self.bytes_read.saturating_add(bytes.len() as u64);
        }
        self.resolved.insert(alias, true);
        Ok(Some(self.recent.insert(alias, bytes)))
    }

    /// Container bodies currently held for an immediate repeat, and their
    /// bytes. Bounded by [`RECENT_CONTAINERS`] whatever the session length.
    #[must_use]
    pub fn retained_containers(&self) -> (usize, usize) {
        (self.recent.len(), self.recent.retained_bytes())
    }

    /// [`Self::container`], owned, for a caller that must move the bytes onto
    /// the audio worker.
    pub fn take_container(&mut self, alias: u32) -> io::Result<Option<Vec<u8>>> {
        Ok(self.container(alias)?.map(<[u8]>::to_vec))
    }
}

pub fn read_kind_three(
    source: &dyn AssetSource,
    index: &mut Option<SoundIndex>,
    alias: u32,
) -> io::Result<Option<Vec<u8>>> {
    if index.is_none() {
        *index = Some(SoundIndex::load(source, VOICE_INDEX_LIMIT)?);
    }
    let Some(index) = index.as_ref() else {
        return Ok(None);
    };
    let Some(entry) = SOUND_KINDS
        .iter()
        .find(|entry| entry.kind == lycoris_engine::world::audio::VOICE_KIND)
    else {
        return Ok(None);
    };
    let table = index.table(entry)?;
    let Ok(slot) = table.slot_of(alias) else {
        return Ok(None);
    };
    let disk_bytes = source.size(table.disk())?;
    let Some(range) = table.span(slot, disk_bytes)? else {
        return Ok(None);
    };
    let length = range.end - range.start;
    if length == 0 || length > VOICE_BODY_LIMIT {
        return Ok(None);
    }
    Ok(Some(source.read_range(
        table.disk(),
        range.start,
        length,
    )?))
}

#[cfg(test)]
#[path = "../tests/unit/voice_source/tests.rs"]
mod tests;
