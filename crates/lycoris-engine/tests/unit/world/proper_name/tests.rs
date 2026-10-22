fn set_name(person: &mut crate::personal::PersonalData, words: &[u16]) {
    let name = &mut person.prefix_mut()[0x2c..0x4c];
    name.fill(0);
    for (at, word) in words.iter().take(16).enumerate() {
        name[at * 2..at * 2 + 2].copy_from_slice(&word.to_le_bytes());
    }
}

#[test]
fn personal_name_stops_at_zero_and_caps_at_sixteen_glyphs() {
    let mut person = crate::personal::PersonalData::cleared();
    set_name(&mut person, &[0x1111, 0x2222, 0, 0x3333]);
    assert_eq!(person.proper_name_words(), vec![0x1111, 0x2222]);
    let sixteen = (1..=16).collect::<Vec<u16>>();
    set_name(&mut person, &sixteen);
    assert_eq!(person.proper_name_words(), sixteen);
}
