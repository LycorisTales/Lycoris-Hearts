//! Build identity is read out of the source, never inferred from its name.
//!
//! The synthetic cases pin the rules. No game bytes are copied into the
//! repository.
use lycoris_core::{DiskIndex, GameBuild};
use lycoris_formats::{
    build::{BUILD_ID_FILE, BuildIdentity, BuildRejection, identify, rejection},
    source::AssetSource,
};
use std::io;

/// A source that carries only what build detection is allowed to look at.
struct Source {
    boot: Vec<String>,
    cnf: Option<Vec<u8>>,
    overlay: Option<Vec<u8>>,
    /// Reported size of disk file 27, when it must differ from the bytes held.
    claimed_size: Option<u64>,
}
impl Source {
    fn empty() -> Self {
        Self {
            boot: Vec::new(),
            cnf: None,
            overlay: None,
            claimed_size: None,
        }
    }
    fn with_overlay(bytes: &[u8]) -> Self {
        Self {
            overlay: Some(bytes.to_vec()),
            ..Self::empty()
        }
    }
}
impl AssetSource for Source {
    fn boot_names(&self) -> Vec<String> {
        self.boot.clone()
    }
    fn system_cnf(&self) -> io::Result<Option<Vec<u8>>> {
        Ok(self.cnf.clone())
    }
    fn indices(&self) -> Vec<DiskIndex> {
        vec![BUILD_ID_FILE]
    }
    fn size(&self, _: DiskIndex) -> io::Result<u64> {
        if let Some(size) = self.claimed_size {
            return Ok(size);
        }
        self.overlay
            .as_ref()
            .map(|b| b.len() as u64)
            .ok_or_else(|| io::ErrorKind::NotFound.into())
    }
    fn read_range(&self, _: DiskIndex, _: u64, _: u64) -> io::Result<Vec<u8>> {
        self.overlay
            .clone()
            .ok_or_else(|| io::ErrorKind::NotFound.into())
    }
}

fn origins(identity: &BuildIdentity) -> Vec<&str> {
    identity
        .evidence
        .iter()
        .map(|e| e.origin.as_str())
        .collect()
}

/// Assert a refusal by its named diagnostic, reporting the real outcome on
/// failure. `unwrap_err` is denied in this workspace, tests included.
fn assert_rejected(result: io::Result<BuildIdentity>, expected: BuildRejection) {
    let actual = match &result {
        Ok(identity) => format!("accepted as {}", identity.product_code),
        Err(error) => rejection(error).map_or_else(
            || format!("unnamed diagnostic: {error}"),
            |k| k.code().into(),
        ),
    };
    assert_eq!(actual, expected.code());
}

/// Both releases identify from the same two keys, in the same way.
#[test]
fn both_releases_identify_from_boot_and_save_namespace() -> io::Result<()> {
    for (boot, cnf, namespace, code, build) in [
        (
            "SLUS_212.62",
            "BOOT2 = cdrom0:\\SLUS_212.62;1\nVER = 1.00",
            &b"pad BASLUS-21262-* pad"[..],
            "SLUS-21262",
            GameBuild::Usa,
        ),
        (
            "SLPM_658.00",
            "BOOT2 = cdrom0:\\SLPM_658.00;1\nVER = 1.00",
            &b"pad BISLPM-65800-* pad"[..],
            "SLPM-65800",
            GameBuild::Japan,
        ),
    ] {
        // The dump key alone: no ISO9660 filesystem, no boot executable.
        let dump = Source::with_overlay(namespace);
        let identity = identify(&dump)?;
        assert_eq!(identity.build, build);
        assert_eq!(identity.product_code, code);
        assert!(
            origins(&identity)
                .iter()
                .all(|o| o.contains("disk file 27"))
        );

        // The disc: three agreeing pieces of evidence, same answer.
        let disc = Source {
            boot: vec![boot.into(), "SYSTEM.CNF".into()],
            cnf: Some(cnf.as_bytes().to_vec()),
            ..Source::with_overlay(namespace)
        };
        let full = identify(&disc)?;
        assert_eq!(full.build, build);
        assert_eq!(full.evidence.len(), 3);
        assert_eq!(full.save_namespace, identity.save_namespace);
        assert!(origins(&full).iter().any(|o| o.contains("root directory")));
        assert!(origins(&full).iter().any(|o| o.contains("SYSTEM.CNF")));
    }
    Ok(())
}

#[test]
fn malformed_and_ambiguous_evidence_is_rejected_by_name() {
    // Nothing at all.
    assert_rejected(identify(&Source::empty()), BuildRejection::NoEvidence);
    // Two keys, two answers.
    let conflict = Source {
        boot: vec!["SLUS_212.62".into()],
        cnf: Some(b"BOOT2 = cdrom0:\\SLPM_658.00;1".to_vec()),
        ..Source::empty()
    };
    assert_rejected(identify(&conflict), BuildRejection::ConflictingIds);
    // The disc key and the game's own data disagree.
    let crossed = Source {
        boot: vec!["SLPM_658.00".into()],
        ..Source::with_overlay(b"BASLUS-21262-*")
    };
    assert_rejected(identify(&crossed), BuildRejection::ConflictingIds);
    // A namespace whose region letter and product code come from different
    // releases is ambiguous, not a Japanese disc.
    assert_rejected(
        identify(&Source::with_overlay(b"BISLUS-21262-*")),
        BuildRejection::SaveNamespaceRegion,
    );
    // Malformed BOOT2.
    for (line, expected) in [
        (
            &b"BOOT2 = cdrom0:\\BOOT.ELF;1"[..],
            BuildRejection::Boot2Syntax,
        ),
        (
            &b"BOOT2 = host0:\\SLUS_212.62"[..],
            BuildRejection::Boot2Source,
        ),
        (&b"BOOT2 ="[..], BuildRejection::Boot2Syntax),
    ] {
        let source = Source {
            cnf: Some(line.to_vec()),
            ..Source::with_overlay(b"BASLUS-21262-*")
        };
        assert_rejected(identify(&source), expected);
    }
    // A present but undecodable overlay fails closed rather than falling back
    // to the remaining keys.
    let truncated = Source {
        boot: vec!["SLUS_212.62".into()],
        ..Source::with_overlay(b"SLE")
    };
    assert_rejected(identify(&truncated), BuildRejection::OverlayUndecodable);
    // An overlay past the read budget is refused before it is allocated.
    let oversized = Source {
        claimed_size: Some(64 * 1024 * 1024),
        ..Source::with_overlay(b"BASLUS-21262-*")
    };
    assert_rejected(identify(&oversized), BuildRejection::OverlayBudget);
}
