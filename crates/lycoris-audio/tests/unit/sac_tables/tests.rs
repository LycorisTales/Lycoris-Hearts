use super::*;
use lycoris_formats::sac::{idct, pass1, pass3};

fn scratch() -> io::Result<PathBuf> {
    static SERIAL: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let serial = SERIAL.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join(format!(
        "../../target/sac-table-tests/{}-{serial}",
        std::process::id()
    ));
    fs::create_dir_all(&path)?;
    Ok(path)
}

fn synthetic_tables() -> decoder::Tables {
    decoder::Tables {
        pass1: pass1::Tables {
            transform: [[0; 4]; 16],
            lookup: [[0; 2]; 512],
        },
        idct: idct::Tables {
            vectors: [[0; 4]; 256],
        },
        pass3: pass3::Tables {
            window: [[0; 4]; 128],
            synthesis: [[0; 4]; 8],
        },
    }
}

#[test]
fn table_search_rejects_corruption_and_finds_relocated_synthetic_data() -> io::Result<()> {
    let mut payload = 0x0100_0404u32.to_le_bytes().to_vec();
    payload.extend_from_slice(&0x6c40_0300u32.to_le_bytes());
    payload.extend_from_slice(b"synthetic table bytes");
    let digest = Sha256::digest_hex(&payload);
    let mut boot = vec![0; 132];
    boot.extend_from_slice(&payload);
    assert_eq!(
        find_verified_payload(&boot, 0x6c40_0300, payload.len(), &digest)?,
        payload
    );
    assert!(
        find_verified_payload(&boot[..boot.len() - 1], 0x6c40_0300, payload.len(), &digest)
            .is_err()
    );
    boot[143] ^= 1;
    assert!(find_verified_payload(&boot, 0x6c40_0300, payload.len(), &digest).is_err());
    Ok(())
}

#[test]
fn malformed_inputs_never_enable_an_implicit_fallback() -> io::Result<()> {
    assert!(from_payloads(&[0; 4400], &[0; 4144], &[0; 2208]).is_err());
    assert!(resolve(None, None).is_err());
    let directory = scratch()?;
    let missing = directory.join("absent.bin");
    assert!(resolve(Some(&[missing.clone(), missing.clone(), missing]), None).is_err());
    assert!(from_game(&directory).is_err());
    let paths = PAYLOAD_NAMES.map(|name| directory.join(name));
    for path in &paths {
        fs::write(path, vec![0u8; 8192])?;
    }
    assert!(read_files(&paths).is_err());
    fs::remove_dir_all(directory)?;
    Ok(())
}

#[test]
fn cache_reuses_tables_and_reloads_changed_files_without_caching_errors() -> io::Result<()> {
    let directory = scratch()?;
    let file = directory.join("source.bin");
    fs::write(&file, [1])?;
    let first = InputRevision::Game(FileRevision::capture(&file)?);
    let mut cache = TableCache::default();
    assert!(
        cache
            .get_or_load(first.clone(), || Err(invalid("test rejection")))
            .is_err()
    );
    assert!(cache.entries.is_empty());
    let a = cache.get_or_load(first.clone(), || Ok(synthetic_tables()))?;
    let b = cache.get_or_load(first, || Err(invalid("must not load twice")))?;
    assert!(Arc::ptr_eq(&a, &b));
    fs::write(&file, [1, 2])?;
    let changed = InputRevision::Game(FileRevision::capture(&file)?);
    let c = cache.get_or_load(changed, || Ok(synthetic_tables()))?;
    assert!(!Arc::ptr_eq(&a, &c));
    fs::remove_dir_all(directory)?;
    Ok(())
}

#[test]
#[ignore = "requires LYCORIS_GAME_PATH pointing to a local game ISO or boot image"]
fn local_game_tables_are_verified_and_shared() -> io::Result<()> {
    let path = std::env::var_os("LYCORIS_GAME_PATH")
        .map(PathBuf::from)
        .ok_or_else(|| io::Error::other("set LYCORIS_GAME_PATH"))?;
    let payloads = extract_payloads(&path)?;
    for (payload, digest) in payloads.iter().zip(DIGESTS) {
        assert_eq!(Sha256::digest_hex(payload), digest);
    }
    let a = from_game(&path)?;
    let b = from_game(&path)?;
    assert!(Arc::ptr_eq(&a, &b));
    Ok(())
}
