use super::*;
use crate::{
    checkpoint::WorldState,
    game_state::{ITEM_PARAMETER_BYTES, SessionSeed},
    personal::PersonalData,
    world::{PlaybackPolicy, World},
};
use lycoris_core::{GameBuild, sha256::Sha256};
use std::{io, sync::Arc};

fn put_i32(person: &mut PersonalData, offset: usize, value: i32) {
    person.prefix_mut()[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
}

fn projection_digest(camp: &CampPresentation) -> String {
    let mut hasher = Sha256::new();
    camp.fold_digest(&mut |word| hasher.update(&word.to_le_bytes()));
    hasher.finish_hex()
}

#[test]
fn settings_child_hides_camp_projection_without_replacing_its_party_and_clock() -> io::Result<()> {
    let mut seed = SessionSeed::blank(
        GameBuild::Usa,
        "camp-settings-projection".into(),
        Arc::from(vec![0u8; ITEM_PARAMETER_BYTES]),
    )?;
    let ready = seed.ready_mut().unwrap();
    ready.state.config.set_current_character(1);
    ready.state.config.set_party([1, 0, 0, 0, 0]);
    ready.state.people.get_mut(1).unwrap().set_money(1_234);
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    world.install_session_seed(ready.clone());
    assert!(world.game_mode.menu.start(3));
    world
        .game_mode
        .menu
        .refresh_tag_states(Some(&ready.state.flags));
    assert!(world.game_mode.menu.select_tag(5));
    let before = world.camp_presentation().unwrap();
    assert!(world.game_mode.menu.confirm());
    assert_eq!(world.camp_presentation(), Some(before.clone()));
    let request = world.game_mode.menu.admit_settings(20, 3).unwrap();
    assert!(world.camp_presentation().is_none());
    world
        .game_mode
        .menu
        .complete_settings(request, crate::world::game_mode::CampSettingsOutcome::Back)?;
    assert!(world.camp_presentation().is_none());
    assert!(world.game_mode.menu.initialize_settings_return());
    assert_eq!(world.camp_presentation(), Some(before));
    assert_eq!(world.game_mode.menu.selection, 5);
    Ok(())
}

#[test]
fn live_party_projection_and_checkpoint_restore_preserve_cards_money_clock_and_digest()
-> io::Result<()> {
    let mut seed = SessionSeed::blank(
        GameBuild::Usa,
        "camp-projection-fixture".to_owned(),
        Arc::from(vec![0u8; ITEM_PARAMETER_BYTES]),
    )?;
    let ready = seed
        .ready_mut()
        .ok_or_else(|| io::Error::other("missing ready seed"))?;
    ready.state.config.set_current_character(1);
    // Slot zero and the out-of-range id are absent, while a later valid
    // configured slot remains represented for the native page to choose.
    ready.state.config.set_party([1, 0, 304, 500, 0]);
    let zero = ready
        .state
        .people
        .get_mut(0)
        .ok_or_else(|| io::Error::other("person 0"))?;
    put_i32(zero, 0, 999);
    let jack = ready
        .state
        .people
        .get_mut(1)
        .ok_or_else(|| io::Error::other("Jack"))?;
    put_i32(jack, 0, 37);
    put_i32(jack, 4, 60);
    put_i32(jack, 8, 5);
    put_i32(jack, 12, 80);
    jack.prefix_mut()[0x24] = 67;
    jack.prefix_mut()[0x25] = 7;
    jack.prefix_mut()[0x11] = 0b101;
    put_i32(jack, 0x50, 123_456);
    jack.prefix_mut()[0x58] = 4;
    jack.prefix_mut()[0x59] = 3;
    jack.set_money(2_345);
    jack.prefix_mut()[0x2c..0x30].copy_from_slice(&[0x34, 0x12, 0x78, 0x56]);
    let last = ready
        .state
        .people
        .get_mut(304)
        .ok_or_else(|| io::Error::other("person 304"))?;
    put_i32(last, 0, 12);
    last.prefix_mut()[0x25] = 9;
    ready.state.flags.set(1800 + 3 * (4 - 1) + 1, true);

    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    world.install_session_seed(ready.clone());
    assert!(
        world.camp_presentation().is_none(),
        "inactive camp has no overlay facts"
    );
    world.game_mode.menu.active = true;
    world.map.world_clock.counters = [120, 420];
    world.map.world_clock.selected = 1;
    let first = world
        .camp_presentation()
        .ok_or_else(|| io::Error::other("missing camp"))?;
    assert_eq!(first.current_character, 1);
    assert_eq!(first.money, 2_345);
    assert_eq!(first.vp_gauge, 67);
    assert_eq!(
        first.clock, 420,
        "selected live clock, not the first raw counter"
    );
    assert_eq!(
        first.party[0],
        Some(CampPartyCard {
            character: 1,
            name_words: [0x1234, 0x5678, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0],
            level: 7,
            experience_group: 2,
            total_experience: 123_456,
            hp: 37,
            max_hp: 65,
            skill: 4,
            skill_rank: 3,
            skill_known: true,
            face_variant: 0,
            leader: false,
            ailment: 0,
        })
    );
    assert_eq!(
        first.party[1], None,
        "zero is a native party hole, not person 0"
    );
    assert_eq!(first.party[2].map(|card| card.character), Some(304));
    assert_eq!(
        first.party[3], None,
        "invalid character has no personal record"
    );
    assert_eq!(first.party[4], None);
    let first_digest = projection_digest(&first);
    let mut gauge_changed = first.clone();
    gauge_changed.vp_gauge += 1;
    assert_ne!(projection_digest(&gauge_changed), first_digest);
    let mut renamed = first.clone();
    renamed.party[0].as_mut().unwrap().name_words[0] ^= 1;
    assert_ne!(
        projection_digest(&renamed),
        first_digest,
        "live name glyphs affect published digest"
    );
    let checkpoint = WorldState::capture(&world);

    {
        let live = world
            .session_seed
            .as_mut()
            .ok_or_else(|| io::Error::other("lost seed"))?;
        let jack = live
            .state
            .people
            .get_mut(1)
            .ok_or_else(|| io::Error::other("lost Jack"))?;
        put_i32(jack, 0, 15);
    }
    let hp_digest = projection_digest(
        &world
            .camp_presentation()
            .ok_or_else(|| io::Error::other("lost HP card"))?,
    );
    assert_ne!(
        hp_digest, first_digest,
        "card HP is part of the TickSnapshot digest fold"
    );
    world
        .session_seed
        .as_mut()
        .ok_or_else(|| io::Error::other("lost seed"))?
        .state
        .people
        .get_mut(1)
        .ok_or_else(|| io::Error::other("lost Jack"))?
        .set_money(8_765);
    let money_digest = projection_digest(
        &world
            .camp_presentation()
            .ok_or_else(|| io::Error::other("lost money card"))?,
    );
    assert_ne!(money_digest, hp_digest, "live money changes the digest");
    world
        .session_seed
        .as_mut()
        .ok_or_else(|| io::Error::other("lost seed"))?
        .state
        .flags
        .set(1800 + 3 * (4 - 1) + 1, false);
    let skill_digest = projection_digest(
        &world
            .camp_presentation()
            .ok_or_else(|| io::Error::other("lost skill card"))?,
    );
    assert_ne!(
        skill_digest, money_digest,
        "live skill knowledge changes the digest"
    );
    world.map.world_clock.counters[1] = 960;
    let clock_digest = projection_digest(
        &world
            .camp_presentation()
            .ok_or_else(|| io::Error::other("lost clock card"))?,
    );
    assert_ne!(
        clock_digest, skill_digest,
        "selected world-clock changes the digest"
    );
    let changed = world
        .camp_presentation()
        .ok_or_else(|| io::Error::other("lost camp"))?;
    assert_eq!(changed.party[0].map(|card| card.hp), Some(15));
    assert!(
        !changed.party[0]
            .ok_or_else(|| io::Error::other("lost card"))?
            .skill_known
    );
    assert_eq!((changed.money, changed.clock), (8_765, 960));
    assert_ne!(projection_digest(&changed), first_digest);

    checkpoint.restore(&mut world)?;
    let restored = world
        .camp_presentation()
        .ok_or_else(|| io::Error::other("lost restored camp"))?;
    assert_eq!(restored, first);
    assert_eq!(projection_digest(&restored), first_digest);
    Ok(())
}
