use super::*;
use lycoris_core::sha256::Sha256;
use lycoris_formats::sac::{builtin, work};

#[test]
fn built_in_tables_match_their_identities_and_are_shared() -> io::Result<()> {
    let payloads: [&[u8]; 3] = [&builtin::PASS1, &builtin::IDCT, &builtin::PASS3];
    for ((payload, length), digest) in payloads
        .into_iter()
        .zip(work::TABLE_LENGTHS)
        .zip(work::TABLE_HASHES)
    {
        assert_eq!(payload.len(), length);
        assert_eq!(Sha256::digest_hex(payload), digest);
    }
    assert!(Arc::ptr_eq(&tables()?, &tables()?));
    Ok(())
}

#[test]
fn a_corrupted_table_is_refused() {
    let mut idct = builtin::IDCT;
    idct[100] ^= 1;
    assert!(
        work::QualifiedTables::from_payloads([&builtin::PASS1, &idct, &builtin::PASS3]).is_err()
    );
}
