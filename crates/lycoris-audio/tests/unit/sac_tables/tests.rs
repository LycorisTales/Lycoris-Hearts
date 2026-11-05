use super::*;
use lycoris_formats::sac::{builtin, work};

#[test]
fn built_in_tables_have_their_lengths_and_are_shared() -> io::Result<()> {
    let payloads: [&[u8]; 3] = [&builtin::PASS1, &builtin::IDCT, &builtin::PASS3];
    for (payload, length) in payloads.into_iter().zip(work::TABLE_LENGTHS) {
        assert_eq!(payload.len(), length);
    }
    assert!(Arc::ptr_eq(&tables()?, &tables()?));
    Ok(())
}
