use super::*;

#[test]
fn split_updates_match_one_update_and_words_are_little_endian() {
    let mut whole = Digest::new();
    whole.update(b"lycoris digest 0123456789");
    let mut split = Digest::new();
    split.update(b"lycoris ");
    split.update(b"digest 0123456789");
    assert_eq!(whole.finish(), split.finish());

    let mut words = Digest::new();
    words.update_words_le(|word| {
        for value in 0..1000u32 {
            word(value);
        }
    });
    let mut bytes = Digest::new();
    for value in 0..1000u32 {
        bytes.update(&value.to_le_bytes());
    }
    assert_eq!(words.finish(), bytes.finish());
    assert_eq!(Digest::digest_hex(b"").len(), 64);
    assert_ne!(Digest::digest_hex(b"a"), Digest::digest_hex(b"b"));
}
