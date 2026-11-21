// Mod feature `global-friend-exp`: after the battle's participant award,
// every recruited friend who earned no award of their own gets the share.

/// Actors 1 and 2 win as attached field-party members. Character 3 is in the
/// configured party but not attached, so it earns no award; 4 and 5 are
/// recruited friends outside the party; 6 was never recruited.
fn friend_world(percent: Option<u32>, experience: u32) -> (World, Interpreter) {
    let mut world = world();
    world.set_global_friend_exp(percent);
    for (index, attached, slot) in [(1, true, Some(0)), (2, true, Some(1)), (3, false, None)] {
        world.battle.plugins.get_mut(&id(index)).unwrap().attached = attached;
        world.battle.character_mut(id(index)).unwrap().party_slot = slot;
    }
    world.battle.acquisition.experience = experience;
    let state = &mut world.session_seed.as_mut().unwrap().state;
    state.config.set_current_character(1);
    state.config.set_party([1, 2, 3, 0, 0]);
    for character in 1..=5 {
        // Attribute bit 0x10: recruited.
        state.people.get_mut(character).unwrap().prefix_mut()[0x10] |= 0x10;
    }
    let mut interpreter = Interpreter::new(state.flags.clone(), EngineRandom::from_seed(1));
    interpreter.values.global = state.global_values;
    (world, interpreter)
}

/// A won battle's first Liquidate, then the reflection requests it queued.
fn liquidate(world: &mut World, interpreter: &mut Interpreter) -> Vec<(u32, u32)> {
    let complete = world
        .battle_liquidate(&mut NoAssets, interpreter, 0x100)
        .unwrap();
    assert!(!complete, "a won battle waits for the reflection");
    world.experience.requests.clone()
}

#[test]
fn off_awards_only_the_participants() {
    let (mut world, mut interpreter) = friend_world(None, 125);
    assert_eq!(
        liquidate(&mut world, &mut interpreter),
        [(1, 125), (2, 125)]
    );
}

#[test]
fn recruited_friends_who_did_not_fight_get_the_share_after_the_participants() {
    let (mut world, mut interpreter) = friend_world(Some(50), 125);
    // 125 * 50 / 100 = 62. Party member 2 gets only its own award; 3 (in the
    // party, not attached) sat the battle out and gets the share like 4 and
    // 5; unrecruited 6 gets nothing.
    assert_eq!(
        liquidate(&mut world, &mut interpreter),
        [(1, 125), (2, 125), (3, 62), (4, 62), (5, 62)]
    );
}

#[test]
fn a_share_that_rounds_to_zero_awards_no_friend() {
    let (mut world, mut interpreter) = friend_world(Some(50), 1);
    assert_eq!(liquidate(&mut world, &mut interpreter), [(1, 1), (2, 1)]);
}

#[test]
fn a_lost_battle_awards_no_share() {
    let (mut world, mut interpreter) = friend_world(Some(50), 125);
    assert!(
        world
            .battle_liquidate(&mut NoAssets, &mut interpreter, 0x200)
            .unwrap()
    );
    assert!(world.experience.requests.is_empty());
}

struct GrowthAssets;
impl EventAssets for GrowthAssets {
    fn party_experience_threshold(&mut self, _group: u8, level: u8) -> io::Result<Option<i32>> {
        Ok(Some(i32::from(level) * 50))
    }
    fn experience_growth(&mut self, _character: u16, level: u8) -> io::Result<Option<[u8; 5]>> {
        Ok(Some([level, 1, 1, 1, 1]))
    }
}

#[test]
fn a_friend_levels_up_like_a_participant_and_leaves_no_results_record() {
    let (mut world, mut interpreter) = friend_world(Some(50), 125);
    liquidate(&mut world, &mut interpreter);
    for _ in 0..3 {
        world.run_experience(&mut GrowthAssets, 1.0).unwrap();
    }
    assert!(world.experience.requests.is_empty());
    let people = &world.session_seed.as_ref().unwrap().state.people;
    let friend = people.get(4).unwrap();
    // Thresholds 0 and 50 pass, 100 does not.
    assert_eq!(
        (crate::experience::total(friend), friend.prefix()[0x25]),
        (62, 2)
    );
    // Only the participants' records wait for the results window.
    assert!(world.experience.take_parameter(4).is_none());
    assert!(world.experience.take_parameter(1).is_some());
}
