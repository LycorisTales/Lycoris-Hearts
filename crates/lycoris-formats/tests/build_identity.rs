//! Build identity is read out of the source, never inferred from its name.
//!
//! The synthetic cases pin the rules; the real-source cases pin the two discs
//! and the extracted USA folder dump. Every real-source case skips with a
//! printed reason when its source is absent, so a skipped run is visibly not
//! evidence. No game bytes are copied into the repository.
//!
//! Real sources are named by environment variable:
//!
//! * `LYCORIS_USA_ISO` — the USA disc image
//! * `LYCORIS_JAPAN_ISO` — the Japanese disc image
//! * `LYCORIS_USA_FOLDER` — an extracted USA folder dump (numbered TOC files)
//! * `LYCORIS_MAIN_ELF` — any build's extracted main executable
use lycoris_core::{DiskIndex, GameBuild};
use lycoris_formats::{
    build::{BUILD_ID_FILE, BuildIdentity, BuildRejection, boot_product, identify, rejection},
    source::{AssetSource, DEFAULT_READ_LIMIT, open_source},
};
use std::{io, path::PathBuf};

fn invalid(message: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message.to_owned())
}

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

/// Locate a real source, or print why the case is being skipped.
fn real_source(variable: &str) -> Option<PathBuf> {
    let Some(value) = std::env::var_os(variable) else {
        println!("skipped: {variable} is not set");
        return None;
    };
    let path = PathBuf::from(value);
    if !path.exists() {
        println!("skipped: {variable} {} does not exist", path.display());
        return None;
    }
    Some(path)
}

fn identify_path(path: &std::path::Path) -> io::Result<BuildIdentity> {
    let source = open_source(path, DEFAULT_READ_LIMIT)?;
    let revision = source.revision()?;
    let identity = identify(source.as_ref())?;
    source.validate_revision(&revision)?;
    Ok(identity)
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

#[test]
fn boot_syntax_and_unknown_build_preserved() -> io::Result<()> {
    assert_eq!(boot_product("slus_212.62"), Some("SLUS-21262".into()));
    assert_eq!(boot_product("SLPM_658.00"), Some("SLPM-65800".into()));
    for bad in [
        "SLUS_21262",
        "SLUS_212.62;1",
        "game-usa.iso",
        "SLUS_ABC.DE",
        "SLXS_212.62",
        "",
    ] {
        assert!(boot_product(bad).is_none(), "{bad} should not parse");
    }
    // A well-formed code we have no disc for keeps its own identity.
    let source = Source {
        boot: vec!["SLES_123.45".into()],
        ..Source::empty()
    };
    let identity = identify(&source)?;
    assert_eq!(identity.build, GameBuild::Unknown);
    assert_eq!(identity.product_code, "SLES-12345");
    assert_eq!(identity.save_namespace, None);
    Ok(())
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

/// The three keys the legacy detector refuses, restated as rules here.
#[test]
fn filename_volume_label_and_executable_strings_are_not_keys() -> io::Result<()> {
    // 1. Nothing in this path takes a path, and the volume id and publisher are
    //    the same on both discs, so neither reaches the answer: a source whose
    //    only ISO9660 names are the shared label still identifies from its data.
    let labelled = Source {
        boot: vec![
            "VOLUME LABEL".into(),
            "PUBLISHER".into(),
            "SYSTEM.CNF".into(),
        ],
        ..Source::with_overlay(b"BASLUS-21262-*")
    };
    assert_eq!(identify(&labelled)?.build, GameBuild::Usa);

    // 2. The main ELF's HDD partition name is the Japanese code in every build,
    //    the USA release included. It must never outvote the game's own data.
    let trap = Source::with_overlay(b"hdd0:PP.SLPM-65800 ... BASLUS-21262-*");
    let identity = identify(&trap)?;
    assert_eq!(identity.build, GameBuild::Usa);
    assert_eq!(identity.save_namespace.as_deref(), Some("BASLUS-21262-*"));
    // On its own that string is not evidence at all.
    assert_rejected(
        identify(&Source::with_overlay(b"hdd0:PP.SLPM-65800")),
        BuildRejection::NoEvidence,
    );

    // 3. Sizes identify a copy, not a build: the same namespace in overlays of
    //    very different sizes gives the same answer, and equal sizes with
    //    different namespaces give different answers.
    let mut padded = b"BISLPM-65800-*".to_vec();
    padded.resize(1 << 20, 0);
    assert_eq!(
        identify(&Source::with_overlay(&padded))?.build,
        identify(&Source::with_overlay(b"BISLPM-65800-*"))?.build
    );
    let usa = Source::with_overlay(b"BASLUS-21262-*");
    let japan = Source::with_overlay(b"BISLPM-65800-*");
    assert_eq!(usa.size(BUILD_ID_FILE)?, japan.size(BUILD_ID_FILE)?);
    assert_ne!(identify(&usa)?.build, identify(&japan)?.build);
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

#[test]
fn usa_iso_identifies_from_its_own_evidence() -> io::Result<()> {
    let Some(path) = real_source("LYCORIS_USA_ISO") else {
        return Ok(());
    };
    let identity = identify_path(&path)?;
    assert_eq!(identity.build, GameBuild::Usa);
    assert_eq!(identity.product_code, "SLUS-21262");
    assert_eq!(identity.save_namespace.as_deref(), Some("BASLUS-21262-*"));
    assert!(origins(&identity).iter().any(|o| o.contains("SLUS_212.62")));
    assert!(
        origins(&identity)
            .iter()
            .any(|o| o.contains("disk file 27"))
    );
    println!(
        "USA ISO: {} {:?}",
        identity.product_code,
        origins(&identity)
    );
    Ok(())
}

/// The Japanese disc is identified the same way the USA disc is: the boot
/// executable plus the save namespace inside overlay `step1_00`. Its filename
/// and its volume label are not consulted.
#[test]
fn japanese_iso_identifies_from_its_own_evidence() -> io::Result<()> {
    let Some(path) = real_source("LYCORIS_JAPAN_ISO") else {
        return Ok(());
    };
    let identity = identify_path(&path)?;
    assert_eq!(identity.build, GameBuild::Japan);
    assert_eq!(identity.product_code, "SLPM-65800");
    assert_eq!(identity.save_namespace.as_deref(), Some("BISLPM-65800-*"));
    assert!(
        origins(&identity).iter().any(|o| o.contains("SLPM_658.00")),
        "expected a boot executable entry: {:?}",
        origins(&identity)
    );
    assert!(
        origins(&identity)
            .iter()
            .any(|o| o.contains("SYSTEM.CNF BOOT2 = SLPM_658.00"))
    );
    assert!(
        origins(&identity)
            .iter()
            .any(|o| o.contains("disk file 27"))
    );
    assert!(
        identity
            .evidence
            .iter()
            .all(|e| e.product_code == "SLPM-65800")
    );
    println!(
        "Japan ISO: {} {:?}",
        identity.product_code,
        origins(&identity)
    );
    Ok(())
}

/// The extracted folder dump has no ISO9660 filesystem, so it identifies from
/// the save namespace alone — and must agree with the disc it came from.
#[test]
fn usa_folder_dump_and_iso_agree() -> io::Result<()> {
    let Some(folder) = real_source("LYCORIS_USA_FOLDER") else {
        return Ok(());
    };
    let dump = identify_path(&folder)?;
    assert_eq!(dump.build, GameBuild::Usa);
    assert_eq!(dump.product_code, "SLUS-21262");
    assert_eq!(dump.save_namespace.as_deref(), Some("BASLUS-21262-*"));
    assert!(
        origins(&dump)
            .iter()
            .all(|o| !o.contains("SYSTEM.CNF") && !o.contains("root directory")),
        "a dump has no ISO9660 evidence: {:?}",
        origins(&dump)
    );
    assert!(origins(&dump).iter().any(|o| o.contains("disk file 27")));
    let Some(iso) = real_source("LYCORIS_USA_ISO") else {
        return Ok(());
    };
    let disc = identify_path(&iso)?;
    assert_eq!(dump.build, disc.build);
    assert_eq!(dump.product_code, disc.product_code);
    assert_eq!(dump.save_namespace, disc.save_namespace);
    println!(
        "USA folder {} == USA ISO {}",
        dump.product_code, disc.product_code
    );
    Ok(())
}

/// Why the volume id is refused: it is the same on both discs, so it can only
/// describe a shared source family, never which release it is.
#[test]
fn the_volume_id_cannot_tell_the_discs_apart() -> io::Result<()> {
    let (Some(usa), Some(japan)) = (
        real_source("LYCORIS_USA_ISO"),
        real_source("LYCORIS_JAPAN_ISO"),
    ) else {
        return Ok(());
    };
    let mut labels = Vec::new();
    for path in [&usa, &japan] {
        use std::io::{Read, Seek, SeekFrom};
        let mut file = std::fs::File::open(path)?;
        file.seek(SeekFrom::Start(16 * 2048))?;
        let mut sector = vec![0u8; 2048];
        file.read_exact(&mut sector)?;
        let field = |start: usize, end: usize| -> io::Result<Vec<u8>> {
            let bytes = sector
                .get(start..end)
                .ok_or_else(|| invalid("short primary volume descriptor"))?;
            Ok(bytes
                .iter()
                .copied()
                .rev()
                .skip_while(|&b| b == b' ')
                .collect::<Vec<_>>()
                .into_iter()
                .rev()
                .collect())
        };
        labels.push((field(40, 72)?, field(318, 446)?));
    }
    let [usa_label, japan_label] = labels.as_slice() else {
        return Err(invalid("expected two volume descriptors"));
    };
    assert_eq!(usa_label, japan_label);
    assert!(!usa_label.0.is_empty());
    // The discs are nonetheless different builds, decided by the real keys.
    assert_ne!(identify_path(&usa)?.build, identify_path(&japan)?.build);
    println!(
        "volume id {:?} is identical on both discs",
        String::from_utf8_lossy(&usa_label.0)
    );
    Ok(())
}

/// Why the executable is refused: every build's main ELF carries the Japanese
/// product code in its HDD partition name, so a grep of it names Japan for the
/// USA game.
#[test]
fn the_main_executable_names_japan_in_every_build() -> io::Result<()> {
    let Some(path) = real_source("LYCORIS_MAIN_ELF") else {
        return Ok(());
    };
    let bytes = std::fs::read(&path)?;
    let contains = |needle: &[u8]| bytes.windows(needle.len()).any(|w| w == needle);
    assert!(
        contains(b"hdd0:PP.SLPM-65800"),
        "{}: expected the leftover HDD partition name",
        path.display()
    );
    assert!(
        !contains(b"BASLUS-21262-*") && !contains(b"BISLPM-65800-*"),
        "the save namespace lives in overlay step1_00, not the executable"
    );
    println!(
        "{}: carries hdd0:PP.SLPM-65800; never used as a key",
        path.display()
    );
    Ok(())
}
