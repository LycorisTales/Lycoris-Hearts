//! Content hashes of immutable, shared source allocations used by diagnostics.
//! This cache owns no source bytes and never substitutes for mutable-state folds.
use lycoris_core::digest::Digest;
use std::{
    collections::BTreeMap,
    sync::{Arc, Weak},
};

const MAX_ENTRIES: usize = 4096;

#[derive(Clone, Default, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub(crate) struct ImmutableDigestCache {
    #[serde(skip)]
    entries: BTreeMap<usize, (Weak<[u8]>, [u8; 32])>,
}

impl ImmutableDigestCache {
    pub(crate) fn digest(&mut self, source: &Arc<[u8]>) -> [u8; 32] {
        let key = Arc::as_ptr(source).cast::<u8>() as usize;
        if let Some((owner, digest)) = self.entries.get(&key)
            && owner.strong_count() != 0
            && std::ptr::addr_eq(owner.as_ptr(), Arc::as_ptr(source))
        {
            return *digest;
        }
        // Weak ownership prevents address reuse while a row is retained and
        // makes Arc::make_mut detach before a formerly cached allocation changes.
        // No pointer identity or cache state contributes to the content digest.
        if self.entries.len() >= MAX_ENTRIES {
            self.entries
                .retain(|_, (owner, _)| owner.strong_count() != 0);
            if self.entries.len() >= MAX_ENTRIES {
                self.entries.clear();
            }
        }
        let mut hash = Digest::new();
        hash.update(source);
        let digest = hash.finish();
        self.entries.insert(key, (Arc::downgrade(source), digest));
        digest
    }
}

#[cfg(test)]
#[path = "../tests/unit/immutable_digest/tests.rs"]
mod tests;
