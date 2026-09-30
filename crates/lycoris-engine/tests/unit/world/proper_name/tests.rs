use super::*;
use crate::game_state::SessionSeed;
use lycoris_core::GameBuild;
use std::{io, sync::Arc};

fn set_name(person: &mut crate::personal::PersonalData, words: &[u16]) {
    let name = &mut person.prefix_mut()[0x2c..0x4c];
    name.fill(0);
    for (at, word) in words.iter().take(16).enumerate() {
        name[at * 2..at * 2 + 2].copy_from_slice(&word.to_le_bytes());
    }
}

#[test]
fn proper_character_reads_live_record_and_current_abstraction() -> io::Result<()> {
    let SessionSeed::Ready(seed) = SessionSeed::blank(
        GameBuild::Usa,
        "proper-live".into(),
        Arc::from(vec![0u8; 28]),
    )?
    else {
        unreachable!()
    };
    let mut world = World::new_session(GameBuild::Usa, Default::default());
    world.install_session_seed(*seed);
    let state = &mut world.session_seed.as_mut().unwrap().state;
    set_name(state.people.get_mut(0).unwrap(), &[0x3141]);
    set_name(state.people.get_mut(1).unwrap(), &[0x3142, 0x3143]);
    set_name(state.people.get_mut(2).unwrap(), &[0x3144]);
    state.config.set_current_character(1);
    state.config.set_party([2, 1, 0, 0, 0]);
    assert_eq!(world.live_proper_character_words(0), Some(vec![0x3141]));
    assert_eq!(
        world.live_proper_character_words(9900),
        Some(vec![0x3142, 0x3143])
    );
    assert_eq!(world.live_proper_character_words(9901), Some(vec![0x3144]));
    // Mutations after the first lookup must not be hidden by a disc cache.
    let state = &mut world.session_seed.as_mut().unwrap().state;
    set_name(state.people.get_mut(2).unwrap(), &[0x4141, 0x4142, 0x4143]);
    state.config.set_current_character(2);
    assert_eq!(
        world.live_proper_character_words(9900),
        Some(vec![0x4141, 0x4142, 0x4143])
    );
    assert_eq!(world.live_proper_character_words(9906), None);
    assert_eq!(world.live_proper_character_words(0x1_0002), None);
    Ok(())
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
