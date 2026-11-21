use lycoris_core::snapshot::address;
use std::{collections::BTreeMap, sync::Arc};

/// `(disk, packed set, index)` of one clip within a source.
type ClipKey = (u32, u32, u32);

/// Clips decoded from animation sources the engine retains. Sources match by
/// content, so equal bytes in separate allocations share one decode. Every
/// allocation held is also indexed by address, so later lookups with it
/// compare an address instead of the bytes. Copies no other owner still holds
/// are released when the next new allocation arrives.
pub(crate) struct RetainedClips<C> {
    sources: Vec<RetainedSource<C>>,
    /// Address of every held copy, to its source.
    by_address: BTreeMap<usize, usize>,
}

struct RetainedSource<C> {
    /// Never empty. Holding a copy keeps its address from being reused for
    /// other bytes while it is indexed.
    copies: Vec<Arc<[u8]>>,
    clips: BTreeMap<ClipKey, Option<C>>,
}

impl<C> Default for RetainedClips<C> {
    fn default() -> Self {
        Self {
            sources: Vec::new(),
            by_address: BTreeMap::new(),
        }
    }
}

impl<C> RetainedClips<C> {
    pub(crate) fn clear(&mut self) {
        self.sources.clear();
        self.by_address.clear();
    }

    /// The source holding these bytes, added when no held copy matches.
    pub(crate) fn intern(&mut self, bytes: &Arc<[u8]>) -> usize {
        let held_at = address(bytes);
        if let Some(&source) = self.by_address.get(&held_at) {
            return source;
        }
        self.release_unshared();
        let source = match self
            .sources
            .iter()
            .position(|held| *held.copies[0] == **bytes)
        {
            Some(source) => {
                self.sources[source].copies.push(bytes.clone());
                source
            }
            None => {
                self.sources.push(RetainedSource {
                    copies: vec![bytes.clone()],
                    clips: BTreeMap::new(),
                });
                self.sources.len() - 1
            }
        };
        self.by_address.insert(held_at, source);
        source
    }

    /// Moves a decoded clip out for one call; `None` when it was never decoded.
    pub(crate) fn take(&mut self, source: usize, key: ClipKey) -> Option<Option<C>> {
        self.sources
            .get_mut(source)
            .and_then(|held| held.clips.get_mut(&key))
            .map(Option::take)
    }

    pub(crate) fn put(&mut self, source: usize, key: ClipKey, clip: Option<C>) {
        if let Some(held) = self.sources.get_mut(source) {
            held.clips.insert(key, clip);
        }
    }

    /// Drops copies nothing outside this cache still holds, keeping one per
    /// source so its bytes stay comparable.
    fn release_unshared(&mut self) {
        let Self {
            sources,
            by_address,
        } = self;
        for source in sources {
            let mut remaining = source.copies.len();
            source.copies.retain(|copy| {
                let release = remaining > 1 && Arc::strong_count(copy) == 1;
                if release {
                    by_address.remove(&address(copy));
                    remaining -= 1;
                }
                !release
            });
        }
    }
}

#[cfg(test)]
#[path = "../tests/unit/retained_clips/tests.rs"]
mod tests;
