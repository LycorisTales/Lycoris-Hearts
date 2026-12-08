use crate::{slz, source::AssetSource};
use lycoris_core::{DiskIndex, GameBuild};
use serde::Serialize;
use std::{collections::BTreeSet, io};

/// Overlay `step1_00`: the disk file whose `.data` carries the save namespace.
pub const BUILD_ID_FILE: DiskIndex = DiskIndex(27);
/// Bound on both the raw overlay read and its decoded chain.
const OVERLAY_BUDGET: u64 = 16 * 1024 * 1024;
/// Bound on the overlay's SLZ/SLE block count.
const OVERLAY_BLOCKS: usize = 64;
/// `B<region><product code>-*`, the shipped save-directory pattern.
const NAMESPACE_LEN: usize = 14;

/// Every way build identification refuses to answer, with a stable code.
///
/// Callers and tests name the diagnostic rather than matching on prose.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub enum BuildRejection {
    /// Neither a boot executable nor a save namespace was found.
    NoEvidence,
    /// Two keys named different product codes.
    ConflictingIds,
    /// `BOOT2` named an executable that is not a product-code filename.
    Boot2Syntax,
    /// `BOOT2` pointed somewhere other than the disc.
    Boot2Source,
    /// The overlay carrying the namespace is larger than the read budget.
    OverlayBudget,
    /// The overlay is present but its compressed chain does not decode.
    OverlayUndecodable,
    /// A namespace's region letter contradicts its own product code.
    SaveNamespaceRegion,
}
impl BuildRejection {
    /// All variants, so a caller can enumerate the diagnostics.
    pub const ALL: [Self; 7] = [
        Self::NoEvidence,
        Self::ConflictingIds,
        Self::Boot2Syntax,
        Self::Boot2Source,
        Self::OverlayBudget,
        Self::OverlayUndecodable,
        Self::SaveNamespaceRegion,
    ];
    pub const fn code(self) -> &'static str {
        match self {
            Self::NoEvidence => "build.no-evidence",
            Self::ConflictingIds => "build.conflicting-ids",
            Self::Boot2Syntax => "build.boot2-syntax",
            Self::Boot2Source => "build.boot2-source",
            Self::OverlayBudget => "build.overlay-budget",
            Self::OverlayUndecodable => "build.overlay-undecodable",
            Self::SaveNamespaceRegion => "build.save-namespace-region",
        }
    }
}
/// The diagnostic an [`identify`] failure carries, or `None` for an I/O error
/// raised below this module.
pub fn rejection(error: &io::Error) -> Option<BuildRejection> {
    let message = error.to_string();
    BuildRejection::ALL
        .into_iter()
        .find(|kind| message.starts_with(kind.code()))
}
fn reject(kind: BuildRejection, detail: impl AsRef<str>) -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidData,
        format!("{}: {}", kind.code(), detail.as_ref()),
    )
}

/// One recovered identifier and where it came from.
#[derive(Debug, Serialize)]
pub struct BuildEvidence {
    pub product_code: String,
    pub origin: String,
    /// The memory-card region letter, used only to name the save namespace.
    pub save_letter: Option<char>,
}
#[derive(Debug, Serialize)]
pub struct BuildIdentity {
    pub build: GameBuild,
    pub product_code: String,
    /// `BASLUS-21262-*` — the game's own statement of what it is, when disk
    /// file 27 was readable. A disc identified from its boot entry alone has
    /// none.
    pub save_namespace: Option<String>,
    pub evidence: Vec<BuildEvidence>,
}

/// `SLUS_212.62` -> `SLUS-21262`. `None` for anything that is not a boot name.
pub fn boot_product(name: &str) -> Option<String> {
    let name = name.to_ascii_uppercase();
    let bytes = name.as_bytes();
    if bytes.len() != 11
        || bytes.get(..2) != Some(b"SL")
        || !matches!(bytes.get(2), Some(b'E' | b'P' | b'U'))
        || !matches!(bytes.get(3), Some(b'S' | b'M'))
        || bytes.get(4) != Some(&b'_')
        || bytes.get(8) != Some(&b'.')
    {
        return None;
    }
    if !bytes
        .get(5..8)?
        .iter()
        .chain(bytes.get(9..11)?)
        .all(u8::is_ascii_digit)
    {
        return None;
    }
    Some(format!(
        "{}-{}{}",
        name.get(..4)?,
        name.get(5..8)?,
        name.get(9..11)?
    ))
}

/// The memory-card region letter a product code's own prefix implies.
///
/// `A` America, `I` Japan, `E` Europe. Prefixes outside this table constrain
/// nothing, so an unrecognised-but-well-formed code is still reported.
const fn expected_save_letter(prefix: &[u8]) -> Option<char> {
    match prefix {
        b"SLUS" => Some('A'),
        b"SLPM" | b"SLPS" => Some('I'),
        b"SLES" => Some('E'),
        _ => None,
    }
}

/// `BASLUS-21262-*` -> `('A', "SLUS-21262")`, for exactly one 14-byte window.
fn save_namespace(span: &[u8]) -> Option<(char, String)> {
    if span.len() != NAMESPACE_LEN
        || span.first() != Some(&b'B')
        || !matches!(span.get(1), Some(b'A' | b'I' | b'E'))
        || span.get(2..4) != Some(b"SL")
        || !matches!(span.get(4), Some(b'E' | b'P' | b'U'))
        || !matches!(span.get(5), Some(b'S' | b'M'))
        || span.get(6) != Some(&b'-')
        || !span.get(7..12)?.iter().all(u8::is_ascii_digit)
        || span.get(12..) != Some(b"-*")
    {
        return None;
    }
    let letter = char::from(*span.get(1)?);
    let code = std::str::from_utf8(span.get(2..12)?).ok()?;
    Some((letter, code.to_owned()))
}

/// The boot executable, from the disc filesystem if the source has one.
fn boot_evidence(source: &dyn AssetSource) -> io::Result<Vec<BuildEvidence>> {
    let mut evidence = Vec::new();
    for name in source.boot_names() {
        if let Some(product_code) = boot_product(&name) {
            evidence.push(BuildEvidence {
                product_code,
                origin: format!("ISO9660 root directory entry {name}"),
                save_letter: None,
            });
        }
    }
    let Some(cnf) = source.system_cnf()? else {
        return Ok(evidence);
    };
    let text = String::from_utf8_lossy(&cnf);
    for line in text.lines() {
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        if !key.trim().eq_ignore_ascii_case("BOOT2") {
            continue;
        }
        let upper = value.trim().to_ascii_uppercase();
        if upper.is_empty() {
            return Err(reject(BuildRejection::Boot2Syntax, "empty BOOT2 line"));
        }
        let Some(name) = upper.strip_prefix("CDROM0:") else {
            return Err(reject(
                BuildRejection::Boot2Source,
                format!("BOOT2 does not boot from the disc: {}", value.trim()),
            ));
        };
        let name = name
            .trim_start_matches('\\')
            .split(';')
            .next()
            .ok_or_else(|| reject(BuildRejection::Boot2Syntax, "empty BOOT2 executable"))?
            .trim();
        let product_code = boot_product(name).ok_or_else(|| {
            reject(
                BuildRejection::Boot2Syntax,
                format!("unrecognized BOOT2 executable syntax: {name}"),
            )
        })?;
        evidence.push(BuildEvidence {
            product_code,
            origin: format!("SYSTEM.CNF BOOT2 = {name}"),
            save_letter: None,
        });
    }
    Ok(evidence)
}
/// The save namespace out of overlay `step1_00`, present in a disc and a dump
/// alike. A source without disk file 27 simply yields nothing.
fn namespace_evidence(source: &dyn AssetSource) -> io::Result<Vec<BuildEvidence>> {
    let size = match source.size(BUILD_ID_FILE) {
        Ok(size) => size,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(error),
    };
    if size > OVERLAY_BUDGET {
        return Err(reject(
            BuildRejection::OverlayBudget,
            format!("disk file {} is {size} bytes", BUILD_ID_FILE.0),
        ));
    }
    let bytes = source.read_range(BUILD_ID_FILE, 0, size)?;
    let blocks = if bytes.starts_with(b"SLZ") || bytes.starts_with(b"SLE") {
        slz::decode_chain(&bytes, OVERLAY_BUDGET as usize, OVERLAY_BLOCKS)
            .map_err(|error| reject(BuildRejection::OverlayUndecodable, error.to_string()))?
    } else {
        vec![bytes]
    };
    let mut evidence = Vec::new();
    for (block, bytes) in blocks.iter().enumerate() {
        for (offset, span) in bytes.windows(NAMESPACE_LEN).enumerate() {
            let Some((letter, product_code)) = save_namespace(span) else {
                continue;
            };
            let expected = product_code
                .as_bytes()
                .get(..4)
                .and_then(expected_save_letter);
            if expected.is_some_and(|expected| expected != letter) {
                return Err(reject(
                    BuildRejection::SaveNamespaceRegion,
                    format!(
                        "disk file {} block {block} +{offset:#x}: B{letter}{product_code}-* \
                         mixes a region letter and a product code from different releases",
                        BUILD_ID_FILE.0
                    ),
                ));
            }
            evidence.push(BuildEvidence {
                product_code,
                origin: format!(
                    "disk file {} (step1_00) block {block} +{offset:#x}",
                    BUILD_ID_FILE.0
                ),
                save_letter: Some(letter),
            });
        }
    }
    Ok(evidence)
}

/// Which release `source` is, from the source itself.
///
/// An unrecognised but well-formed product code is reported as
/// [`GameBuild::Unknown`] with its own code rather than forced into a known
/// release.
pub fn identify(source: &dyn AssetSource) -> io::Result<BuildIdentity> {
    let mut evidence = boot_evidence(source)?;
    evidence.extend(namespace_evidence(source)?);
    let codes: BTreeSet<_> = evidence.iter().map(|e| e.product_code.as_str()).collect();
    if codes.is_empty() {
        return Err(reject(
            BuildRejection::NoEvidence,
            format!(
                "no boot executable and no memory-card namespace in disk file {}",
                BUILD_ID_FILE.0
            ),
        ));
    }
    if codes.len() > 1 {
        let origins: Vec<_> = evidence
            .iter()
            .map(|e| format!("{} from {}", e.product_code, e.origin))
            .collect();
        return Err(reject(
            BuildRejection::ConflictingIds,
            format!("{codes:?} — {}", origins.join("; ")),
        ));
    }
    let product_code = codes
        .into_iter()
        .next()
        .ok_or_else(|| reject(BuildRejection::NoEvidence, "no build evidence"))?
        .to_owned();
    let save_namespace = evidence
        .iter()
        .find_map(|e| e.save_letter)
        .map(|letter| format!("B{letter}{product_code}-*"));
    let build = match product_code.as_str() {
        "SLUS-21262" => GameBuild::Usa,
        "SLPM-65800" => GameBuild::Japan,
        _ => GameBuild::Unknown,
    };
    Ok(BuildIdentity {
        build,
        product_code,
        save_namespace,
        evidence,
    })
}
