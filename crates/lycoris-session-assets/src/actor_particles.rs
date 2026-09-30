use lycoris_core::DiskIndex;
use lycoris_engine::world::MapParticlePack;
use std::{collections::BTreeMap, sync::Arc};

pub(crate) type ActorPackKey = (u32, Option<u8>);

/// Entries the cache holds, and the retention it may own. The same bounds the
/// map cache uses; an actor package is smaller, but the rule is the rule.
const MAX_ENTRIES: usize = 16;
const MAX_BYTES: usize = 64 * 1024 * 1024;

/// Admit one answer, evicting only entries nothing else holds.
///
/// A pinned entry — one a live session still shares by `Arc` — is never
/// dropped: the caller keeps the incoming pack either way, and a cache that
/// cannot own it says so by declining rather than by freeing something a Run
/// is using.
pub(crate) fn cache(
    entries: &mut BTreeMap<ActorPackKey, Option<Arc<MapParticlePack>>>,
    key: ActorPackKey,
    pack: Option<Arc<MapParticlePack>>,
) {
    if entries.contains_key(&key) {
        return;
    }
    let incoming = pack.as_ref().map_or(0, |pack| pack.retained_bytes());
    if incoming > MAX_BYTES {
        return;
    }
    while entries.len() >= MAX_ENTRIES
        || entries
            .values()
            .flatten()
            .map(|pack| pack.retained_bytes())
            .sum::<usize>()
            .saturating_add(incoming)
            > MAX_BYTES
    {
        let victim = entries.iter().find_map(|(key, pack)| {
            pack.as_ref()
                .is_none_or(|pack| Arc::strong_count(pack) == 1)
                .then_some(*key)
        });
        let Some(victim) = victim else {
            return;
        };
        entries.remove(&victim);
    }
    entries.insert(key, pack);
}

/// The source address a report names this tree by. `MapParticlePack::map`
/// carries the disk index for an actor package, so this is the half that says
/// it is one.
pub(crate) fn address(disk: DiskIndex, selector: Option<u8>) -> String {
    match selector {
        Some(selector) => format!("disk {} model {selector}", disk.0),
        None => format!("disk {}", disk.0),
    }
}
