use super::party_select_roster;
use crate::{debug_block::PARTY_SELECT_ALL_FLAG, flags::EventFlags, personal::PersonalStore};

#[test]
fn debug_override_is_live_and_does_not_change_recruitment() -> std::io::Result<()> {
    let mut people = PersonalStore::cleared()?;
    people
        .get_mut(7)
        .ok_or_else(|| std::io::Error::other("personal character 7 missing"))?
        .prefix_mut()[0x10] |= 0x10;
    let mut flags = EventFlags::from_words([0; 256]);

    assert_eq!(party_select_roster(&flags, &people), vec![7]);

    flags.set(PARTY_SELECT_ALL_FLAG, true);
    let all = party_select_roster(&flags, &people);
    assert_eq!(all.len(), 304);
    assert_eq!(all.first(), Some(&1));
    assert_eq!(all.last(), Some(&304));

    flags.set(PARTY_SELECT_ALL_FLAG, false);
    assert_eq!(party_select_roster(&flags, &people), vec![7]);
    assert!(people.get(7).is_some_and(|person| person.recruited()));
    assert!(!people.get(8).is_some_and(|person| person.recruited()));
    Ok(())
}
