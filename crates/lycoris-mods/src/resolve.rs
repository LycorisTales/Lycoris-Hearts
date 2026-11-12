//! Resolving the mod set: switches, duplicate ids, `requires`, targets,
//! clashes, and the operations to apply in order.
//!
//! Nothing here stops the game: a mod or a `[[replace]]` that cannot be used is
//! skipped and reported.
use crate::{
    discover::FoundMod,
    package::{ContentHasher, ModPackage},
};
use lycoris_core::digest::Digest;
use lycoris_formats::vfs::{Address, Step};
use std::{
    collections::{BTreeMap, BTreeSet},
    io,
    sync::Arc,
};

/// One mod as the Mods page and the log show it.
#[derive(Clone, Debug, serde::Serialize)]
pub struct ModStatus {
    pub file_name: String,
    /// The manifest's id, or the file name when the manifest failed. On/off
    /// switches are keyed by this.
    pub id: String,
    /// The manifest's name, or the file name when the manifest failed.
    pub name: String,
    /// Empty when the manifest failed.
    pub version: String,
    pub author: Option<String>,
    pub description: Option<String>,
    pub requires: Vec<String>,
    /// The user's switch (not in the disabled set).
    pub enabled: bool,
    /// Actually applied.
    pub active: bool,
    /// Why the mod is not active.
    pub reason: Option<String>,
    /// Manifest warnings (unknown keys and the like).
    pub warnings: Vec<String>,
    /// For active mods: the content hash (`package::ContentHasher`).
    pub content_hash: Option<[u8; 32]>,
}

/// One replacement to apply.
#[derive(Clone, Debug)]
pub struct Operation {
    /// Index into [`Resolution::mods`].
    pub mod_index: usize,
    /// 0-based index of the `[[replace]]` in that mod's manifest.
    pub replace_index: usize,
    /// The target as written.
    pub target: String,
    pub address: Address,
    pub piece: Arc<[u8]>,
    pub keep_pack_variants: bool,
}

/// Two operations on the same address: the later mod's wins, the earlier one
/// is dropped.
#[derive(Clone, Debug, serde::Serialize)]
pub struct Clash {
    pub address: Address,
    pub winner: usize,
    pub winner_target: String,
    pub loser: usize,
    pub loser_target: String,
}

/// Two operations where one address holds the other (`1207#0.1` and
/// `1207#0.1/1`): both apply, in order, so a later parent replacement
/// overwrites an earlier child edit.
#[derive(Clone, Debug, serde::Serialize)]
pub struct Overlap {
    pub earlier: usize,
    pub earlier_target: String,
    pub later: usize,
    pub later_target: String,
    /// Whether the later operation's address holds the earlier one's.
    pub later_is_parent: bool,
}

/// Something not applied. `mod_index` is `None` only for entries no mod owns;
/// `target` is `None` when the whole mod was skipped.
#[derive(Clone, Debug, serde::Serialize)]
pub struct Skipped {
    pub mod_index: Option<usize>,
    pub target: Option<String>,
    pub reason: String,
}

#[derive(Clone, Debug, serde::Serialize)]
pub struct Resolution {
    /// Every found mod, in mod order.
    pub mods: Vec<ModStatus>,
    /// In application order: mod order, then `[[replace]]` order.
    #[serde(skip)]
    pub operations: Vec<Operation>,
    pub clashes: Vec<Clash>,
    pub overlaps: Vec<Overlap>,
    /// Whole mods skipped (not counting ones switched off) and `[[replace]]`
    /// entries skipped.
    pub skipped: Vec<Skipped>,
    /// Digest over the active mods' ids, versions and content hashes, in order.
    pub fingerprint: [u8; 32],
}

impl Resolution {
    /// No operations to apply.
    pub fn is_empty(&self) -> bool {
        self.operations.is_empty()
    }

    fn mod_label(&self, index: usize) -> String {
        self.mods
            .get(index)
            .map_or_else(|| format!("mod {index}"), |m| format!("`{}`", m.file_name))
    }

    /// Lines for the log.
    pub fn summary(&self) -> Vec<String> {
        let active = self.mods.iter().filter(|m| m.active).count();
        let mut lines = vec![format!(
            "mods: {} found, {} active, {} replacements",
            self.mods.len(),
            active,
            self.operations.len()
        )];
        for m in &self.mods {
            let state = if m.active {
                "active".to_owned()
            } else {
                format!("inactive: {}", m.reason.as_deref().unwrap_or("unknown"))
            };
            let version = if m.version.is_empty() {
                String::new()
            } else {
                format!(" {}", m.version)
            };
            lines.push(format!(
                "mod `{}` ({}{}): {}",
                m.file_name, m.id, version, state
            ));
            for warning in &m.warnings {
                lines.push(format!("  warning: {warning}"));
            }
        }
        for clash in &self.clashes {
            lines.push(format!(
                "clash on {}: {} wins over {}",
                clash.winner_target,
                self.mod_label(clash.winner),
                self.mod_label(clash.loser)
            ));
        }
        for overlap in &self.overlaps {
            lines.push(format!(
                "overlap: {} {} then {} {} (both apply, in that order)",
                self.mod_label(overlap.earlier),
                overlap.earlier_target,
                self.mod_label(overlap.later),
                overlap.later_target
            ));
        }
        for skipped in &self.skipped {
            let Some(target) = &skipped.target else {
                continue; // already on the mod's line
            };
            let owner = skipped
                .mod_index
                .map_or_else(|| "?".to_owned(), |i| self.mod_label(i));
            lines.push(format!("skipped {owner} {target}: {}", skipped.reason));
        }
        lines
    }
}

/// Whether `a` holds `b` (or is it): the same file, and `a`'s region and steps
/// lead to `b`'s.
fn holds(a: &Address, b: &Address) -> bool {
    if a.disk != b.disk {
        return false;
    }
    match (a.region, b.region) {
        (None, _) => a.steps.is_empty() || (b.region.is_none() && b.steps.starts_with(&a.steps)),
        (Some(_), None) => false,
        (Some(ra), Some(rb)) => ra == rb && b.steps.starts_with(&a.steps),
    }
}

/// Parse and check a target. `Err` is the reason it is skipped.
fn parse_target(target: &str) -> Result<Address, String> {
    if !target.starts_with(|c: char| c.is_ascii_digit()) {
        return Err("friendly names need the catalog, which is not built yet; use an exact address such as 1207#0.1/1".to_owned());
    }
    let address: Address = target
        .parse()
        .map_err(|e: io::Error| format!("not a valid address ({e})"))?;
    if address.steps.iter().any(|s| matches!(s, Step::Segment(_))) {
        return Err("a chain segment is not replaced on its own; replace the Kods member that holds the chain".to_owned());
    }
    if let Some((_, None)) = address.region {
        return Err("a whole kind region is not a target; name an entry (1207#0.1) or the whole file (1207)".to_owned());
    }
    Ok(address)
}

/// Work out which mods apply and the operations they make.
pub fn resolve(found: Vec<FoundMod>, disabled: &BTreeSet<String>) -> Resolution {
    let mut mods = Vec::with_capacity(found.len());
    let mut skipped = Vec::new();
    let mut first_by_id: BTreeMap<String, usize> = BTreeMap::new();
    let mut manifest_bytes = Vec::with_capacity(found.len());

    for (index, entry) in found.iter().enumerate() {
        let (id, name, version, author, description, requires, warnings) = match &entry.manifest {
            Ok(m) => (
                m.id.clone(),
                m.name.clone(),
                m.version.clone(),
                m.author.clone(),
                m.description.clone(),
                m.requires.clone(),
                m.warnings.clone(),
            ),
            Err(_) => (
                entry.file_name.clone(),
                entry.file_name.clone(),
                String::new(),
                None,
                None,
                Vec::new(),
                Vec::new(),
            ),
        };
        let enabled = !disabled.contains(&id);
        // The raw manifest feeds the content hash.
        let bytes = match (&entry.package, &entry.manifest) {
            (Ok(package), Ok(_)) => Some(package.read_manifest()),
            _ => None,
        };
        let reason = match (&entry.manifest, &bytes) {
            (Err(e), _) => Some(e.clone()),
            (Ok(_), Some(Err(e))) => Some(format!("mod.toml cannot be read again: {e}")),
            (Ok(_), _) => match first_by_id.get(&id) {
                Some(&first) => Some(format!(
                    "the id `{id}` is already used by `{}`",
                    found[first].file_name
                )),
                None => {
                    first_by_id.insert(id.clone(), index);
                    (!enabled).then(|| "switched off".to_owned())
                }
            },
        };
        manifest_bytes.push(bytes.and_then(Result::ok));
        if let Some(reason) = &reason
            && enabled
        {
            skipped.push(Skipped {
                mod_index: Some(index),
                target: None,
                reason: reason.clone(),
            });
        }
        mods.push(ModStatus {
            file_name: entry.file_name.clone(),
            id,
            name,
            version,
            author,
            description,
            requires,
            enabled,
            active: reason.is_none(),
            reason,
            warnings,
            content_hash: None,
        });
    }

    // `requires`, to a fixed point so a skip carries down a chain.
    loop {
        let active: BTreeSet<&str> = mods
            .iter()
            .filter(|m| m.active)
            .map(|m| m.id.as_str())
            .collect();
        let mut drop = Vec::new();
        for (index, m) in mods.iter().enumerate() {
            if !m.active {
                continue;
            }
            if let Some(missing) = m.requires.iter().find(|r| !active.contains(r.as_str())) {
                let why = match first_by_id.get(missing).map(|&i| &mods[i]) {
                    None => "which is not in the mods folder".to_owned(),
                    Some(other) if !other.enabled => "which is switched off".to_owned(),
                    Some(other) => format!(
                        "which is not active: {}",
                        other.reason.as_deref().unwrap_or("skipped")
                    ),
                };
                drop.push((index, format!("requires `{missing}`, {why}")));
            }
        }
        if drop.is_empty() {
            break;
        }
        for (index, reason) in drop {
            mods[index].active = false;
            mods[index].reason = Some(reason.clone());
            skipped.push(Skipped {
                mod_index: Some(index),
                target: None,
                reason,
            });
        }
    }

    // Operations, content hashes and clashes.
    let mut operations: Vec<Operation> = Vec::new();
    let mut clashes = Vec::new();
    let mut overlaps = Vec::new();
    for (index, entry) in found.iter().enumerate() {
        if !mods[index].active {
            continue;
        }
        let (Ok(package), Ok(manifest)) = (&entry.package, &entry.manifest) else {
            continue;
        };
        let Some(bytes) = &manifest_bytes[index] else {
            continue;
        };
        let mut hasher = ContentHasher::new(bytes);
        for (replace_index, replace) in manifest.replaces.iter().enumerate() {
            let piece = read_piece(package, &replace.file);
            hasher.file(&replace.file, piece.as_ref().ok().map(|p| &p[..]));
            let mut skip = |reason: String| {
                skipped.push(Skipped {
                    mod_index: Some(index),
                    target: Some(replace.target.clone()),
                    reason,
                });
            };
            let address = match parse_target(&replace.target) {
                Ok(address) => address,
                Err(reason) => {
                    skip(reason);
                    continue;
                }
            };
            let piece = match piece {
                Ok(piece) => piece,
                Err(reason) => {
                    skip(reason);
                    continue;
                }
            };
            let op = Operation {
                mod_index: index,
                replace_index,
                target: replace.target.clone(),
                address,
                piece,
                keep_pack_variants: replace.keep_pack_variants,
            };
            if let Some(at) = operations.iter().position(|o| o.address == op.address) {
                let lost = operations.remove(at);
                clashes.push(Clash {
                    address: op.address.clone(),
                    winner: index,
                    winner_target: op.target.clone(),
                    loser: lost.mod_index,
                    loser_target: lost.target,
                });
            }
            for earlier in &operations {
                let later_is_parent = holds(&op.address, &earlier.address);
                if later_is_parent || holds(&earlier.address, &op.address) {
                    overlaps.push(Overlap {
                        earlier: earlier.mod_index,
                        earlier_target: earlier.target.clone(),
                        later: index,
                        later_target: op.target.clone(),
                        later_is_parent,
                    });
                }
            }
            operations.push(op);
        }
        mods[index].content_hash = Some(hasher.finish());
    }

    let mut digest = Digest::new();
    digest.update(b"lycoris-mods-fingerprint-v1");
    for m in mods.iter().filter(|m| m.active) {
        digest.update(&(m.id.len() as u64).to_le_bytes());
        digest.update(m.id.as_bytes());
        digest.update(&(m.version.len() as u64).to_le_bytes());
        digest.update(m.version.as_bytes());
        digest.update(&m.content_hash.unwrap_or_default());
    }
    Resolution {
        mods,
        operations,
        clashes,
        overlaps,
        skipped,
        fingerprint: digest.finish(),
    }
}

fn read_piece(package: &ModPackage, file: &str) -> Result<Arc<[u8]>, String> {
    match package.read(file) {
        Ok(data) => Ok(data.into()),
        Err(e) if e.kind() == io::ErrorKind::NotFound => {
            Err(format!("the file `{file}` is not in the mod"))
        }
        Err(e) => Err(format!("the file `{file}` cannot be read: {e}")),
    }
}
